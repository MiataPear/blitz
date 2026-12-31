//! The tools agents have, and reading a model's calls to them.

use blitz_core::TabId;
use blitz_core::page::{PageKey, plain_words};
use serde_json::{Map, Value, json};

use crate::rules::shown;
use crate::sites::web;
use crate::words::visible;

/// Most agents and steps in a plan, and the longest name of an agent.
const MAX_AGENTS: usize = 3;
const MAX_STEPS: usize = 8;
const MAX_NAME: usize = 24;

/// The most a call's arguments may hold, in bytes.
const MAX_ARGUMENTS: usize = 256 * 1024;
/// The longest texts, in characters.
const MAX_SOUGHT: usize = 200;
const MAX_TYPED: usize = 10_000;
const MAX_ADDRESS: usize = 2_000;
const MAX_SAID: usize = 1_000;
const MAX_RESULT: usize = 4_000;
const MAX_STEP: usize = 100;
const MAX_FIELDS: usize = 50;
/// The furthest one call scrolls, in screens.
const MAX_SCROLL: f64 = 10.0;
/// Page scripts hold whole numbers up to 53 bits.
const MAX_PLACE: u64 = 1 << 53;

/// Who does what, as Bolt sets it up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub agents: Vec<Job>,
    pub steps: Vec<String>,
}

/// One agent's part of a [`Plan`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub name: String,
    pub work: String,
}

/// What to type into one field of a form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub item: u32,
    pub text: String,
}

/// A call that is well formed. Whether it may happen is up to [`crate::rules`].
#[derive(Debug, Clone, PartialEq)]
pub enum Tool {
    ReadPage {
        tab: Option<TabId>,
        from: usize,
    },
    Find {
        tab: Option<TabId>,
        text: String,
    },
    /// Without a text, waits for the page to load.
    WaitFor {
        text: Option<String>,
        gone: bool,
    },
    ListTabs,
    Click {
        item: u32,
        consequential: bool,
    },
    Type {
        item: u32,
        text: String,
        replace: bool,
    },
    FillForm(Vec<Entry>),
    Choose {
        item: u32,
        option: String,
        consequential: bool,
    },
    PressKey {
        item: u32,
        key: PageKey,
        consequential: bool,
    },
    /// In screens; negative goes up.
    Scroll {
        item: Option<u32>,
        down: f32,
    },
    /// A whole `http` or `https` address, written the way the engine writes it.
    OpenAddress(String),
    History(Travel),
    /// An address like that of [`Tool::OpenAddress`].
    OpenTab(String),
    SwitchTab(TabId),
    CloseTab(TabId),
    /// `step` counts from 0, as in [`Plan::steps`]. Models count from 1.
    UpdateStep {
        step: usize,
        state: StepMark,
    },
    AskUser(String),
    Finish {
        result: String,
        done: bool,
    },
}

/// Where to go in a tab's history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Travel {
    Back,
    Forward,
    Reload,
}

/// How a step is going.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepMark {
    Running,
    Done,
    /// It needs the person's attention.
    Flagged,
}

/// The names of keys, as web pages call them.
const KEYS: [(&str, PageKey); 13] = [
    ("Enter", PageKey::Enter),
    ("Tab", PageKey::Tab),
    ("Escape", PageKey::Escape),
    ("Space", PageKey::Space),
    ("Backspace", PageKey::Backspace),
    ("ArrowUp", PageKey::Up),
    ("ArrowDown", PageKey::Down),
    ("ArrowLeft", PageKey::Left),
    ("ArrowRight", PageKey::Right),
    ("PageUp", PageKey::PageUp),
    ("PageDown", PageKey::PageDown),
    ("Home", PageKey::Home),
    ("End", PageKey::End),
];
const TRAVELS: [(&str, Travel); 3] = [
    ("back", Travel::Back),
    ("forward", Travel::Forward),
    ("reload", Travel::Reload),
];
const MARKS: [(&str, StepMark); 3] = [
    ("running", StepMark::Running),
    ("done", StepMark::Done),
    ("flagged", StepMark::Flagged),
];

const TAB: &str = "A tab's number from list_tabs. Leave it out for the tab you are working in.";
const ITEM: &str = "The item's number from the newest read_page or find.";
const CONSEQUENTIAL: &str = "True if this buys, pays, sends, posts, deletes, books, signs up, \
accepts terms or gives access, whatever the item is called. The user is then asked first.";
const ADDRESS: &str = "A whole address starting with http:// or https://.";

/// The definition of `start_task`, which only Bolt itself gets.
#[must_use]
pub fn start_task() -> Value {
    let agent = object(
        &json!({
            "name": text(MAX_NAME, "A short name that says what the agent does. Each has its own."),
            "work": text(MAX_SAID, "What this agent has to find out or do, and what to report."),
        }),
        &["name", "work"],
    );
    tool(
        "start_task",
        "Start work on web pages. Agents read and act on the tabs the user shared and on tabs they \
         open. Use one agent unless parts of the work are independent. Agents don't talk to each \
         other: each reports to you.",
        &json!({
            "agents": {
                "type": "array", "minItems": 1, "maxItems": MAX_AGENTS, "items": agent,
                "description": "One to three agents, each with one job.",
            },
            "steps": {
                "type": "array", "maxItems": MAX_STEPS,
                "items": text(MAX_STEP, "A few words, such as “Compare prices”."),
                "description": "The steps the user sees, in order. At most eight.",
            },
        }),
        &["agents", "steps"],
    )
}

/// The definitions of every tool agents can have.
#[must_use]
pub fn definitions() -> Vec<Value> {
    let mut all = reading();
    all.extend(acting());
    all.extend(moving());
    all.extend(reporting());
    all
}

fn reading() -> Vec<Value> {
    vec![
        tool(
            "read_page",
            "Read a page: its text, with links, buttons and fields in place as [number kind] name. \
             A long page comes in parts: if the answer gives a `next`, call again with it as \
             `from` to read on, and don't take the page as read until there is none. Numbers stop \
             working when the page is replaced: then read it again.",
            &json!({
                "tab": number(TAB),
                "from": number("The `next` of the reading before, as it was given. Leave it out to \
                                start at the top. Never work it out yourself."),
            }),
            &[],
        ),
        tool(
            "find",
            "Find items on a page by their text. Gives at most 50, and stops after a few seconds \
             on a large page without saying so. Finding little or nothing doesn't prove that it \
             isn't there: read the page to be sure.",
            &json!({ "tab": number(TAB), "text": text(MAX_SOUGHT, "The words to look for.") }),
            &["text"],
        ),
        tool(
            "wait_for",
            "Wait up to 15 seconds for text to appear on the page or go from it. Without `text`, \
             wait for the page to load.",
            &json!({
                "text": text(MAX_SOUGHT, "The words to wait for."),
                "gone": flag("True to wait until the words are gone."),
            }),
            &[],
        ),
        tool(
            "list_tabs",
            "List the tabs you may use, with their numbers, titles and addresses.",
            &json!({}),
            &[],
        ),
    ]
}

fn acting() -> Vec<Value> {
    vec![
        tool(
            "click",
            "Click an item. Dropdowns can't be clicked: use choose. Fields needn't be clicked \
             before type. An answer such as “changed” doesn't prove that nothing happened: read \
             the page before you try again.",
            &json!({ "item": number(ITEM), "consequential": flag(CONSEQUENTIAL) }),
            &["item"],
        ),
        tool(
            "type",
            "Type text into a field. It doesn't press Enter. You can't type into password, card or \
             code fields: tell the user to type them directly into the page. Never ask for secrets \
             in chat. If this fails, read the page before you try again.",
            &json!({
                "item": number(ITEM),
                "text": text(MAX_TYPED, "The text. Only a large field takes line breaks."),
                "replace": flag("True, or left out, replaces what the field holds. False adds to \
                                 its end."),
            }),
            &["item", "text"],
        ),
        tool(
            "fill_form",
            "Type into several fields together, replacing what they hold. It doesn't send the \
             form. For dropdowns use choose, and for checkboxes click. If this fails, some fields \
             may be filled already: read the page before you try again.",
            &json!({
                "fields": {
                    "type": "array", "minItems": 1, "maxItems": MAX_FIELDS,
                    "description": "Each field once.",
                    "items": object(
                        &json!({ "item": number(ITEM), "text": text(MAX_TYPED, "The text.") }),
                        &["item", "text"],
                    ),
                },
            }),
            &["fields"],
        ),
        tool(
            "choose",
            "Pick an option of a dropdown. This is the only way to use one: clicks and keys don't \
             work on it. If this fails, read the page before you try again.",
            &json!({
                "item": number(ITEM),
                "option": text(MAX_SOUGHT, "The option's text, as read_page gives it."),
                "consequential": flag(CONSEQUENTIAL),
            }),
            &["item", "option"],
        ),
        tool(
            "press_key",
            "Press a key on an item. Enter in a field can send its form or message, so the user is \
             often asked first. Backspace only works in fields, Enter doesn't work on checkboxes and \
             radio buttons, and no key works on dropdowns: use click and choose. An answer such as \
             “changed” doesn't prove that nothing happened: read the page before you try again.",
            &json!({
                "item": number(ITEM),
                "key": one_of(&KEYS, "The key."),
                "consequential": flag(CONSEQUENTIAL),
            }),
            &["item", "key"],
        ),
        tool(
            "scroll",
            "Scroll the page, or the part of it that holds an item. read_page doesn't need this: \
             use it for pages that load more as you scroll.",
            &json!({
                "item": number("An item in the part to scroll. Leave it out for the whole page."),
                "down": {
                    "type": "number", "minimum": -MAX_SCROLL, "maximum": MAX_SCROLL,
                    "description": "How far, in screens. Negative goes up.",
                },
            }),
            &["down"],
        ),
    ]
}

fn moving() -> Vec<Value> {
    vec![
        tool(
            "open_address",
            "Go to an address in the tab you are working in. The user is asked before a site that \
             is new to this task.",
            &json!({ "address": text(MAX_ADDRESS, ADDRESS) }),
            &["address"],
        ),
        tool(
            "history",
            "Go back or forward in the tab you are working in, or load its page again.",
            &json!({ "go": one_of(&TRAVELS, "Where to go.") }),
            &["go"],
        ),
        tool(
            "open_tab",
            "Open an address in a new tab, behind the one that the user looks at, and work in it. The user is asked before a site that is new to this \
             task.",
            &json!({ "address": text(MAX_ADDRESS, ADDRESS) }),
            &["address"],
        ),
        tool(
            "switch_tab",
            "Work in another tab. The tab that the user looks at stays the same.",
            &json!({ "tab": number("The tab's number from list_tabs.") }),
            &["tab"],
        ),
        tool(
            "close_tab",
            "Close a tab that you opened. The user's own tabs can't be closed.",
            &json!({ "tab": number("The tab's number from list_tabs.") }),
            &["tab"],
        ),
    ]
}

fn reporting() -> Vec<Value> {
    vec![
        tool(
            "update_step",
            "Mark a step of the plan, for the user to see.",
            &json!({
                "step": {
                    "type": "integer", "minimum": 1, "maximum": MAX_STEPS,
                    "description": "The step's number. The first is 1.",
                },
                "state": one_of(&MARKS, "Use “flagged” if it needs the user's attention."),
            }),
            &["step", "state"],
        ),
        tool(
            "ask_user",
            "Ask the user a question and wait for the answer. Never ask for passwords, card \
             numbers, CVVs, PINs, one-time codes, security codes, or API keys in chat.",
            &json!({ "question": text(MAX_SAID, "One short, clear question.") }),
            &["question"],
        ),
        tool(
            "finish",
            "End your job and report the result.",
            &json!({
                "result": text(MAX_RESULT, "What you found or did, and what is not done. Short Markdown, for the user to read."),
                "done": flag("True only if the whole job is done."),
            }),
            &["result", "done"],
        ),
    ]
}

fn tool(name: &str, description: &str, fields: &Value, required: &[&str]) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": name,
            "description": description,
            "parameters": object(fields, required),
        },
    })
}

fn object(fields: &Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": fields,
        "required": required,
        "additionalProperties": false,
    })
}

fn number(description: &str) -> Value {
    json!({ "type": "integer", "minimum": 0, "description": description })
}

fn flag(description: &str) -> Value {
    json!({ "type": "boolean", "description": description })
}

fn text(most: usize, description: &str) -> Value {
    json!({ "type": "string", "maxLength": most, "description": description })
}

fn one_of<T>(names: &[(&str, T)], description: &str) -> Value {
    let names: Vec<&str> = names.iter().map(|(name, _)| *name).collect();
    json!({ "type": "string", "enum": names, "description": description })
}

/// Read the arguments of `start_task`. The error is for the model.
pub fn plan(arguments: &str) -> Result<Plan, String> {
    read_plan(arguments).map_err(|why| format!("start_task: {why}"))
}

/// Read a model's call to a tool of [`definitions`]. The error is for the model.
pub fn parse(name: &str, arguments: &str) -> Result<Tool, String> {
    let read = match name {
        "read_page" => read_page,
        "find" => find,
        "wait_for" => wait_for,
        "list_tabs" => |fields: Fields| fields.none_but(&[]).map(|()| Tool::ListTabs),
        "click" => click,
        "type" => type_text,
        "fill_form" => fill_form,
        "choose" => choose,
        "press_key" => press_key,
        "scroll" => scroll,
        "open_address" => |fields: Fields| fields.only_address().map(Tool::OpenAddress),
        "history" => history,
        "open_tab" => |fields: Fields| fields.only_address().map(Tool::OpenTab),
        "switch_tab" => |fields: Fields| fields.only_tab().map(Tool::SwitchTab),
        "close_tab" => |fields: Fields| fields.only_tab().map(Tool::CloseTab),
        "update_step" => update_step,
        "ask_user" => ask_user,
        "finish" => finish,
        _ => {
            return Err(format!(
                "There is no tool named “{}”. Use only the tools you were given.",
                shown(name, 40)
            ));
        }
    };
    object_in(arguments)
        .and_then(|object| read(Fields(&object)))
        .map_err(|why| format!("{name}: {why}"))
}

fn read_page(fields: Fields) -> Result<Tool, String> {
    fields.none_but(&["tab", "from"])?;
    Ok(Tool::ReadPage {
        tab: fields.tab()?,
        from: fields
            .whole("from", MAX_PLACE)?
            .map_or(Ok(0), usize::try_from)
            .map_err(|_| "`from` is too large".to_string())?,
    })
}

fn find(fields: Fields) -> Result<Tool, String> {
    fields.none_but(&["tab", "text"])?;
    Ok(Tool::Find {
        tab: fields.tab()?,
        text: needed("text", fields.words("text", MAX_SOUGHT)?)?,
    })
}

fn wait_for(fields: Fields) -> Result<Tool, String> {
    fields.none_but(&["text", "gone"])?;
    let text = fields.words("text", MAX_SOUGHT)?;
    if text.is_none() && fields.get("text").is_some() {
        return Err("`text` holds nothing that can be seen".to_string());
    }
    let gone = fields.flag("gone")?.unwrap_or(false);
    if gone && text.is_none() {
        return Err("`gone` needs a `text` to wait for".to_string());
    }
    Ok(Tool::WaitFor { text, gone })
}

fn click(fields: Fields) -> Result<Tool, String> {
    fields.none_but(&["item", "consequential"])?;
    Ok(Tool::Click {
        item: needed("item", fields.item()?)?,
        consequential: fields.flag("consequential")?.unwrap_or(false),
    })
}

fn type_text(fields: Fields) -> Result<Tool, String> {
    fields.none_but(&["item", "text", "replace"])?;
    let Entry { item, text } = fields.entry()?;
    Ok(Tool::Type {
        item,
        text,
        replace: fields.flag("replace")?.unwrap_or(true),
    })
}

fn fill_form(fields: Fields) -> Result<Tool, String> {
    fields.none_but(&["fields"])?;
    let mut entries: Vec<Entry> = Vec::new();
    for value in fields.list("fields", 1, MAX_FIELDS)? {
        let entry = Fields::of(value, "fields")?;
        entry.none_but(&["item", "text"])?;
        let entry = entry.entry()?;
        if entries.iter().any(|other| other.item == entry.item) {
            return Err(format!("`fields` holds item {} twice", entry.item));
        }
        entries.push(entry);
    }
    Ok(Tool::FillForm(entries))
}

fn choose(fields: Fields) -> Result<Tool, String> {
    fields.none_but(&["item", "option", "consequential"])?;
    Ok(Tool::Choose {
        item: needed("item", fields.item()?)?,
        option: needed("option", fields.text("option", MAX_SOUGHT)?)?.to_string(),
        consequential: fields.flag("consequential")?.unwrap_or(false),
    })
}

fn press_key(fields: Fields) -> Result<Tool, String> {
    fields.none_but(&["item", "key", "consequential"])?;
    Ok(Tool::PressKey {
        item: needed("item", fields.item()?)?,
        key: fields.one_of("key", &KEYS)?,
        consequential: fields.flag("consequential")?.unwrap_or(false),
    })
}

fn scroll(fields: Fields) -> Result<Tool, String> {
    fields.none_but(&["item", "down"])?;
    let down = match fields.get("down") {
        None => None,
        Some(value) => Some(
            value
                .as_f64()
                .filter(|down| down.abs() <= MAX_SCROLL)
                .ok_or_else(|| {
                    format!("`down` must be a number of screens from -{MAX_SCROLL} to {MAX_SCROLL}")
                })?,
        ),
    };
    Ok(Tool::Scroll {
        item: fields.item()?,
        down: needed("down", down)? as f32,
    })
}

fn history(fields: Fields) -> Result<Tool, String> {
    fields.none_but(&["go"])?;
    fields.one_of("go", &TRAVELS).map(Tool::History)
}

fn update_step(fields: Fields) -> Result<Tool, String> {
    fields.none_but(&["step", "state"])?;
    let step = needed("step", fields.whole("step", MAX_STEPS as u64)?)?;
    Ok(Tool::UpdateStep {
        step: (step as usize)
            .checked_sub(1)
            .ok_or("`step` counts from 1")?,
        state: fields.one_of("state", &MARKS)?,
    })
}

fn ask_user(fields: Fields) -> Result<Tool, String> {
    fields.none_but(&["question"])?;
    needed("question", fields.words("question", MAX_SAID)?).map(Tool::AskUser)
}

fn finish(fields: Fields) -> Result<Tool, String> {
    fields.none_but(&["result", "done"])?;
    Ok(Tool::Finish {
        result: needed("result", fields.words("result", MAX_RESULT)?)?,
        done: needed("done", fields.flag("done")?)?,
    })
}

fn read_plan(arguments: &str) -> Result<Plan, String> {
    let object = object_in(arguments)?;
    let fields = Fields(&object);
    fields.none_but(&["agents", "steps"])?;
    let mut agents: Vec<Job> = Vec::new();
    for value in fields.list("agents", 1, MAX_AGENTS)? {
        let job = Fields::of(value, "agents")?;
        job.none_but(&["name", "work"])?;
        let name = needed("name", job.text("name", MAX_SAID)?)?;
        // Cut without a mark, as the panel shows it all the time.
        let name: String = shown(name, MAX_SAID).chars().take(MAX_NAME).collect();
        let name = needed(
            "name",
            Some(name.trim_end()).filter(|name| !name.is_empty()),
        )?;
        let lower = name.to_lowercase();
        if agents
            .iter()
            .any(|other| other.name.to_lowercase() == lower)
        {
            return Err(format!(
                "each agent needs its own `name` within {MAX_NAME} characters"
            ));
        }
        agents.push(Job {
            name: name.to_string(),
            work: needed("work", job.words("work", MAX_SAID)?)?,
        });
    }
    let steps = fields
        .list("steps", 0, MAX_STEPS)?
        .iter()
        .map(|step| {
            step.as_str()
                .map(|step| shown(step, MAX_STEP))
                .filter(|step| !step.is_empty())
                .ok_or_else(|| "each of `steps` must be a short text".to_string())
        })
        .collect::<Result<_, _>>()?;
    Ok(Plan { agents, steps })
}

/// The JSON object in a call's arguments. Some models send nothing if a tool needs nothing.
fn object_in(arguments: &str) -> Result<Map<String, Value>, String> {
    if arguments.len() > MAX_ARGUMENTS {
        return Err("the arguments are too long".to_string());
    }
    if arguments.trim().is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_str(arguments) {
        Ok(value) if names_written(arguments) != names_kept(&value) => {
            Err("a field is given twice in one object".to_string())
        }
        Ok(Value::Object(object)) => Ok(object),
        Ok(_) => Err("the arguments must be a JSON object".to_string()),
        Err(error) => Err(format!("the arguments are not valid JSON ({error})")),
    }
}

/// How many fields valid JSON gives, counting one that is repeated each time. Outside of texts, only
/// a field has a colon.
fn names_written(json: &str) -> usize {
    let (mut names, mut in_text, mut escaped) = (0, false, false);
    for byte in json.bytes() {
        match byte {
            _ if escaped => escaped = false,
            b'\\' if in_text => escaped = true,
            b'"' => in_text = !in_text,
            b':' if !in_text => names += 1,
            _ => {}
        }
    }
    names
}

/// How many fields are left once it is read, where the last of a repeated one wins.
fn names_kept(value: &Value) -> usize {
    match value {
        Value::Object(object) => object.len() + object.values().map(names_kept).sum::<usize>(),
        Value::Array(list) => list.iter().map(names_kept).sum(),
        _ => 0,
    }
}

/// What a call must hold.
fn needed<T>(name: &str, value: Option<T>) -> Result<T, String> {
    value.ok_or_else(|| format!("`{name}` is missing or empty"))
}

/// The fields of a call. Each reader gives `None` for one that is missing or null.
#[derive(Clone, Copy)]
struct Fields<'a>(&'a Map<String, Value>);

impl<'a> Fields<'a> {
    fn of(value: &'a Value, list: &str) -> Result<Self, String> {
        value
            .as_object()
            .map(Self)
            .ok_or_else(|| format!("each of `{list}` must be an object"))
    }

    fn none_but(self, names: &[&str]) -> Result<(), String> {
        match self.0.keys().find(|name| !names.contains(&name.as_str())) {
            Some(other) => Err(format!("there is no field `{}`", shown(other, 40))),
            None => Ok(()),
        }
    }

    fn get(self, name: &str) -> Option<&'a Value> {
        self.0.get(name).filter(|value| !value.is_null())
    }

    fn whole(self, name: &str, most: u64) -> Result<Option<u64>, String> {
        self.get(name)
            .map(|value| {
                value
                    .as_u64()
                    .filter(|number| *number <= most)
                    .ok_or_else(|| format!("`{name}` must be a whole number from 0 to {most}"))
            })
            .transpose()
    }

    fn item(self) -> Result<Option<u32>, String> {
        let number = self.whole("item", u64::from(u32::MAX))?;
        Ok(number.and_then(|number| u32::try_from(number).ok()))
    }

    fn tab(self) -> Result<Option<TabId>, String> {
        Ok(self.whole("tab", u64::MAX)?.map(TabId))
    }

    fn flag(self, name: &str) -> Result<Option<bool>, String> {
        self.get(name)
            .map(|value| {
                value
                    .as_bool()
                    .ok_or_else(|| format!("`{name}` must be true or false"))
            })
            .transpose()
    }

    fn text(self, name: &str, most: usize) -> Result<Option<&'a str>, String> {
        let Some(value) = self.get(name) else {
            return Ok(None);
        };
        let text = value
            .as_str()
            .ok_or_else(|| format!("`{name}` must be text"))?;
        // `most` characters fit in four times as many bytes, so a huge text isn't counted.
        if text.len() > most * 4 || text.chars().count() > most {
            return Err(format!("`{name}` is longer than {most} characters"));
        }
        Ok(Some(text))
    }

    /// Text that people are shown, or that is looked for in what they are shown. `None` if nothing
    /// of it can be seen.
    fn words(self, name: &str, most: usize) -> Result<Option<String>, String> {
        Ok(self.text(name, most)?.and_then(|text| {
            let text: String = plain_words(text, most)
                .chars()
                .filter_map(visible)
                .collect();
            Some(text.trim().to_string()).filter(|text| !text.is_empty())
        }))
    }

    fn entry(self) -> Result<Entry, String> {
        let text = needed("text", self.text("text", MAX_TYPED)?)?;
        if text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        {
            return Err("`text` holds control characters".to_string());
        }
        Ok(Entry {
            item: needed("item", self.item()?)?,
            text: text.to_string(),
        })
    }

    fn list(self, name: &str, least: usize, most: usize) -> Result<&'a [Value], String> {
        self.get(name)
            .and_then(Value::as_array)
            .filter(|list| (least..=most).contains(&list.len()))
            .map(Vec::as_slice)
            .ok_or_else(|| format!("`{name}` must be a list of {least} to {most}"))
    }

    fn one_of<T: Clone>(self, name: &str, names: &[(&str, T)]) -> Result<T, String> {
        let given = self.get(name).and_then(Value::as_str).unwrap_or_default();
        names
            .iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(given))
            .map(|(_, value)| value.clone())
            .ok_or_else(|| {
                let names: Vec<&str> = names.iter().map(|(name, _)| *name).collect();
                format!("`{name}` must be one of {}", names.join(", "))
            })
    }

    fn only_tab(self) -> Result<TabId, String> {
        self.none_but(&["tab"])?;
        needed("tab", self.tab()?)
    }

    /// The address as the engine writes it, so that what is checked is what is opened.
    fn only_address(self) -> Result<String, String> {
        self.none_but(&["address"])?;
        let address = needed("address", self.text("address", MAX_ADDRESS)?)?;
        web(address).map(String::from).ok_or_else(|| {
            "`address` must be a whole address, such as https://example.com/page, with no user name"
                .to_string()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(clippy::too_many_lines)] // One for each tool.
    fn examples() -> Vec<(&'static str, Value, Tool)> {
        let tab = Some(TabId(3));
        vec![
            (
                "read_page",
                json!({"tab": 3, "from": 900}),
                Tool::ReadPage { tab, from: 900 },
            ),
            (
                "find",
                json!({"tab": 3, "text": "total"}),
                Tool::Find {
                    tab,
                    text: "total".into(),
                },
            ),
            (
                "wait_for",
                json!({"text": "Loading", "gone": true}),
                Tool::WaitFor {
                    text: Some("Loading".into()),
                    gone: true,
                },
            ),
            ("list_tabs", json!({}), Tool::ListTabs),
            (
                "click",
                json!({"item": 12, "consequential": true}),
                Tool::Click {
                    item: 12,
                    consequential: true,
                },
            ),
            (
                "type",
                json!({"item": 4, "text": "Ada\nLovelace", "replace": false}),
                Tool::Type {
                    item: 4,
                    text: "Ada\nLovelace".into(),
                    replace: false,
                },
            ),
            (
                "fill_form",
                json!({"fields": [{"item": 4, "text": "Ada"}, {"item": 5, "text": ""}]}),
                Tool::FillForm(vec![
                    Entry {
                        item: 4,
                        text: "Ada".into(),
                    },
                    Entry {
                        item: 5,
                        text: String::new(),
                    },
                ]),
            ),
            (
                "choose",
                json!({"item": 6, "option": "Large", "consequential": true}),
                Tool::Choose {
                    item: 6,
                    option: "Large".into(),
                    consequential: true,
                },
            ),
            (
                "press_key",
                json!({"item": 4, "key": "Enter", "consequential": true}),
                Tool::PressKey {
                    item: 4,
                    key: PageKey::Enter,
                    consequential: true,
                },
            ),
            (
                "scroll",
                json!({"item": 7, "down": -1.5}),
                Tool::Scroll {
                    item: Some(7),
                    down: -1.5,
                },
            ),
            (
                "open_address",
                json!({"address": "https://example.com/a?b=c"}),
                Tool::OpenAddress("https://example.com/a?b=c".into()),
            ),
            (
                "history",
                json!({"go": "back"}),
                Tool::History(Travel::Back),
            ),
            (
                "open_tab",
                json!({"address": "HTTP://Example.com"}),
                Tool::OpenTab("http://example.com/".into()),
            ),
            ("switch_tab", json!({"tab": 3}), Tool::SwitchTab(TabId(3))),
            ("close_tab", json!({"tab": 3}), Tool::CloseTab(TabId(3))),
            (
                "update_step",
                json!({"step": 1, "state": "done"}),
                Tool::UpdateStep {
                    step: 0,
                    state: StepMark::Done,
                },
            ),
            (
                "ask_user",
                json!({"question": "Which size?"}),
                Tool::AskUser("Which size?".into()),
            ),
            (
                "finish",
                json!({"result": "It costs €5.", "done": true}),
                Tool::Finish {
                    result: "It costs €5.".into(),
                    done: true,
                },
            ),
        ]
    }

    /// Every object in a schema names its fields and takes no others.
    fn check_closed(schema: &Value) {
        if schema["type"] == "object" {
            assert_eq!(schema["additionalProperties"], false, "{schema}");
            let fields = schema["properties"].as_object().expect("fields");
            for name in schema["required"].as_array().expect("required") {
                assert!(fields.contains_key(name.as_str().expect("a name")));
            }
            fields.values().for_each(check_closed);
        } else if schema["type"] == "array" {
            check_closed(&schema["items"]);
        }
    }

    fn fails(name: &str, arguments: &str, problem: &str) {
        let why = parse(name, arguments).expect_err(arguments);
        assert!(why.contains(name) && why.contains(problem), "{why}");
        assert!(why.chars().count() <= 400, "{why}");
    }

    #[test]
    fn every_definition_parses_its_own_example() {
        let definitions = definitions();
        let examples = examples();
        assert_eq!(definitions.len(), examples.len());
        for (definition, (name, arguments, tool)) in definitions.iter().zip(examples) {
            assert_eq!(definition["type"], "function");
            let function = &definition["function"];
            assert_eq!(function["name"], name);
            assert!(
                function["description"]
                    .as_str()
                    .is_some_and(|text| !text.is_empty())
            );
            check_closed(&function["parameters"]);
            // The example uses everything the definition offers.
            let offered = function["parameters"]["properties"]
                .as_object()
                .expect("fields");
            let used = arguments.as_object().expect("an object");
            assert_eq!(offered.len(), used.len(), "{name}");
            assert!(
                offered.keys().all(|field| used.contains_key(field)),
                "{name}"
            );
            assert_eq!(parse(name, &arguments.to_string()), Ok(tool));
            // And whatever isn't required can go, or be null.
            let required = function["parameters"]["required"]
                .as_array()
                .expect("required");
            let (mut least, mut nulls) = (used.clone(), used.clone());
            least.retain(|field, _| required.contains(&json!(field)));
            for (field, value) in &mut nulls {
                if !required.contains(&json!(field)) {
                    *value = Value::Null;
                }
            }
            let least = parse(name, &Value::from(least).to_string());
            assert!(least.is_ok(), "{least:?}");
            assert_eq!(least, parse(name, &Value::from(nulls).to_string()));
        }
        check_closed(&start_task()["function"]["parameters"]);
        assert_eq!(start_task()["function"]["name"], "start_task");
    }

    #[test]
    fn what_is_left_out_is_the_careful_choice() {
        assert_eq!(
            parse("click", r#"{"item": 1}"#),
            Ok(Tool::Click {
                item: 1,
                consequential: false
            })
        );
        assert_eq!(parse("list_tabs", " "), Ok(Tool::ListTabs));
        assert_eq!(
            parse("read_page", ""),
            Ok(Tool::ReadPage { tab: None, from: 0 })
        );
        assert_eq!(
            parse("wait_for", "{}"),
            Ok(Tool::WaitFor {
                text: None,
                gone: false
            })
        );
        assert_eq!(
            parse("press_key", r#"{"item": 1, "key": "arrowdown"}"#),
            Ok(Tool::PressKey {
                item: 1,
                key: PageKey::Down,
                consequential: false
            })
        );
    }

    #[test]
    fn every_key_can_be_pressed() {
        let definition = &definitions()[8]["function"];
        assert_eq!(definition["name"], "press_key");
        let keys = definition["parameters"]["properties"]["key"]["enum"]
            .as_array()
            .expect("keys");
        assert_eq!(keys.len(), 13);
        for key in keys {
            let call = json!({"item": 1, "key": key}).to_string();
            assert!(parse("press_key", &call).is_ok(), "{key}");
        }
    }

    #[test]
    fn broken_calls_explain_themselves() {
        fails("click", r#"{"item": 1"#, "JSON");
        fails("click", "[1]", "object");
        fails("click", "{}", "`item`");
        fails("teleport", "{}", "no tool");
        fails("start_task", "{}", "no tool");
        fails("scroll", r#"{"down": 1e9}"#, "`down`");
        fails("scroll", r#"{"down": 1e999}"#, "JSON");
        fails("scroll", r#"{"down": NaN}"#, "JSON");
        fails("scroll", r#"{"down": "NaN"}"#, "`down`");
        fails("click", r#"{"item": 1, "x\u202e": 2}"#, "`x`");
        fails("click", r#"{"item": "1"}"#, "`item`");
        fails("click", r#"{"item": -1}"#, "`item`");
        fails("click", r#"{"item": 1.5}"#, "`item`");
        fails("click", r#"{"item": 4294967296}"#, "`item`");
        fails(
            "click",
            r#"{"item": 1, "consequential": "no"}"#,
            "`consequential`",
        );
        fails("read_page", r#"{"from": 1e30}"#, "`from`");
        fails("read_page", r#"{"from": 18446744073709551615}"#, "`from`");
        fails("switch_tab", r#"{"tab": null}"#, "`tab`");
        fails("find", r#"{"text": " "}"#, "`text`");
        fails("find", &json!({"text": "a".repeat(201)}).to_string(), "200");
        fails("wait_for", r#"{"gone": true}"#, "`text`");
        fails("wait_for", r#"{"text": "\u200b"}"#, "`text`");
        fails("wait_for", r#"{"text": ""}"#, "`text`");
        fails("type", r#"{"item": 1, "text": "a\u0008"}"#, "`text`");
        fails(
            "type",
            &json!({"item": 1, "text": "é".repeat(10_001)}).to_string(),
            "10000",
        );
        fails(
            "type",
            &json!({"item": 1, "text": "a".repeat(300_000)}).to_string(),
            "too long",
        );
        fails("press_key", r#"{"item": 1, "key": "F5"}"#, "`key`");
        fails("history", r#"{"go": "home"}"#, "`go`");
        fails("update_step", r#"{"step": 0, "state": "done"}"#, "`step`");
        fails("update_step", r#"{"step": 9, "state": "done"}"#, "`step`");
        fails("fill_form", r#"{"fields": []}"#, "`fields`");
        fails("fill_form", r#"{"fields": [{"item": 1}]}"#, "`text`");
        fails(
            "fill_form",
            r#"{"fields": [{"item": 1, "text": "a", "b": 1}]}"#,
            "`b`",
        );
        let twice = r#"{"fields": [{"item": 1, "text": "a"}, {"item": 1, "text": "b"}]}"#;
        fails("fill_form", twice, "twice");
        fails("finish", r#"{"result": "x"}"#, "`done`");
        for address in [
            "example.com",
            "javascript:1",
            "file:///C:/",
            "https://a.com@b.com",
            "",
        ] {
            fails(
                "open_address",
                &json!({ "address": address }).to_string(),
                "`address`",
            );
            fails(
                "open_tab",
                &json!({ "address": address }).to_string(),
                "`address`",
            );
        }
        // A name as long as this is the model's own noise, and stays out of the answer.
        let why = parse(&"x".repeat(9_000), "{}").expect_err("no such tool");
        assert!(why.chars().count() < 500);
        let why = parse(
            "click",
            &json!({"item": 1, ("y".repeat(9_000)): 1}).to_string(),
        );
        assert!(why.expect_err("no such field").chars().count() < 300);
        assert!(parse("click", &"[".repeat(9_000)).is_err());
    }

    #[test]
    fn what_people_are_told_is_plain_text() {
        assert_eq!(
            parse("ask_user", r#"{"question": " Pay\u202e\u200b?\nNow "}"#),
            Ok(Tool::AskUser("Pay?\nNow".into()))
        );
        fails("ask_user", r#"{"question": "\u200b"}"#, "`question`");
    }

    #[test]
    fn a_field_given_twice_is_refused() {
        for (name, arguments) in [
            (
                "click",
                r#"{"item": 1, "consequential": true, "consequential": false}"#,
            ),
            ("click", r#"{"item": 1, "item": 1}"#),
            ("click", r#"{"item": 1, "\u0069tem": 2}"#),
            // With its backslash ignored, the quote would hide or show the wrong colons.
            ("type", r#"{"item": 1, "text": "\"", "item": 2}"#),
            (
                "fill_form",
                r#"{"fields": [{"item": 1, "text": "a", "text": "b"}]}"#,
            ),
        ] {
            fails(name, arguments, "twice");
        }
        let agents = r#"{"agents": [{"name": "A", "work": "x", "work": "y"}], "steps": []}"#;
        assert!(plan(agents).expect_err("twice").contains("twice"));
        // Colons and quotes in texts are only text.
        let text = r#"{"item": 1, "text": "a: \"b\": \\"}"#;
        assert!(parse("type", text).is_ok());
        let text = r#"{"item": 1, "text": "\": a"}"#;
        assert!(parse("type", text).is_ok());
    }

    /// `value` with the limit in `schema` just met, and just passed. `None` if it has no limit.
    fn at_limit(schema: &Value, name: &str) -> Vec<(Value, Value)> {
        let size = |limit: &str| schema[limit].as_u64().map(|most| most as usize);
        let mut pairs = Vec::new();
        if let Some(most) = size("maxLength") {
            let start = if name == "address" {
                "https://example.com/"
            } else {
                ""
            };
            let long = |length: usize| json!(start.to_string() + &"a".repeat(length - start.len()));
            pairs.push((long(most), long(most + 1)));
        }
        if let Some(most) = size("maxItems") {
            let fields = |count: usize| {
                let one = |item| json!({ "item": item, "text": "a" });
                Value::from((0..count).map(one).collect::<Vec<_>>())
            };
            pairs.push((fields(most), fields(most + 1)));
            pairs.push((fields(1), fields(0)));
        }
        if let Some(least) = schema["minimum"].as_f64() {
            let whole = schema["type"] == "integer";
            let number = |n: f64| if whole { json!(n as i64) } else { json!(n) };
            pairs.push((number(least), number(least - 1.0)));
            if let Some(most) = schema["maximum"].as_f64() {
                pairs.push((number(most), number(most + 1.0)));
            }
        }
        pairs
    }

    #[test]
    fn the_limits_models_are_told_are_the_real_ones() {
        let mut checked = 0;
        for (definition, (name, arguments, _)) in definitions().iter().zip(examples()) {
            let fields = &definition["function"]["parameters"]["properties"];
            for (field, schema) in fields.as_object().expect("fields") {
                for (fits, breaks) in at_limit(schema, field) {
                    let mut call = arguments.clone();
                    call[field] = fits;
                    assert!(parse(name, &call.to_string()).is_ok(), "{name} {field}");
                    call[field] = breaks;
                    assert!(parse(name, &call.to_string()).is_err(), "{name} {field}");
                    checked += 1;
                }
            }
        }
        let form = definitions()[6]["function"]["parameters"]["properties"]["fields"].clone();
        for (fits, breaks) in at_limit(&form["items"]["properties"]["text"], "text") {
            let call = |text| json!({"fields": [{"item": 1, "text": text}]}).to_string();
            assert!(parse("fill_form", &call(fits)).is_ok());
            assert!(parse("fill_form", &call(breaks)).is_err());
            checked += 1;
        }
        assert_eq!(checked, 25);

        let fields = &start_task()["function"]["parameters"]["properties"];
        assert_eq!(fields["agents"]["minItems"], 1);
        assert_eq!(fields["agents"]["maxItems"], 3);
        assert_eq!(fields["steps"]["maxItems"], 8);
        // These two are cut if they are longer.
        let agent = &fields["agents"]["items"]["properties"];
        assert_eq!(agent["name"]["maxLength"], 24);
        assert_eq!(fields["steps"]["items"]["maxLength"], 100);
        for (fits, breaks) in at_limit(&agent["work"], "work") {
            let call = |work| json!({"agents": [{"name": "A", "work": work}], "steps": ["a"]});
            assert!(plan(&call(fits).to_string()).is_ok());
            assert!(plan(&call(breaks).to_string()).is_err());
        }
    }

    fn planned(agents: usize, steps: usize) -> Result<Plan, String> {
        let agents: Vec<Value> = (1..=agents)
            .map(|n| json!({"name": format!("Agent {n}"), "work": "Read"}))
            .collect();
        plan(&json!({"agents": agents, "steps": vec!["Look"; steps]}).to_string())
    }

    #[test]
    fn a_plan_has_one_to_three_agents_and_at_most_eight_steps() {
        for (agents, steps) in [(0, 1), (4, 1), (1, 9)] {
            assert!(planned(agents, steps).is_err(), "{agents} {steps}");
        }
        let full = planned(3, 8).expect("a plan");
        assert_eq!((full.agents.len(), full.steps.len()), (3, 8));
        assert_eq!(
            full.agents[1],
            Job {
                name: "Agent 2".into(),
                work: "Read".into()
            }
        );

        let named = |names: &[&str]| {
            let agents: Vec<Value> = names
                .iter()
                .map(|name| json!({"name": name, "work": "Read"}))
                .collect();
            plan(&json!({"agents": agents, "steps": ["Look"]}).to_string())
        };
        let cut = named(&["The agent that compares prices"]).expect("a plan");
        assert_eq!(cut.agents[0].name, "The agent that compares");
        assert!(cut.agents[0].name.chars().count() <= 24);
        for same in [
            ["Prices", "prices"],
            ["Prices", "Pri\u{200b}ces "],
            [
                "The agent that compares prices",
                "The agent that compares shops",
            ],
        ] {
            let why = named(&same).expect_err("one name for two");
            assert!(why.contains("start_task") && why.contains("name"), "{why}");
        }
        assert!(named(&[" "]).is_err());
        for broken in ["", "{}", "[]", r#"{"agents": 1, "steps": []}"#, "{"] {
            assert!(plan(broken).expect_err(broken).contains("start_task"));
        }
    }
}
