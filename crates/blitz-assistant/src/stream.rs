//! Reading replies: server-sent events, one-piece answers, hidden reasoning, and tool calls.

use std::io::{BufRead, Read};

use serde_json::Value;

use crate::ToolCall;
use crate::problem::{MASK, Problem, server_words, tidy};

/// Longest event accepted, and longest reply kept.
const MAX_EVENT: u64 = 1024 * 1024;
const MAX_REPLY: usize = 512 * 1024;
/// Most tool calls in one reply, the most their arguments may hold together, and the longest name
/// or id.
const MAX_CALLS: usize = 16;
const MAX_ARGUMENTS: usize = 64 * 1024;
const MAX_LABEL: usize = 256;
/// Shortest key masked in tool calls. People with a local server type words such as "test" or
/// "ollama" where a key is asked for, and masking those would silently change what a call says and
/// does. Real keys are far longer. Error text masks every key.
const MIN_SECRET: usize = 12;

const THINK: &str = "<think>";
const THINK_END: &str = "</think>";

/// One line of a streamed reply.
enum Event {
    Chunk(Value),
    /// The server said the reply is complete.
    Done,
    /// The stream ended.
    End,
    /// The connection broke, or nothing came for too long.
    Broken(Problem),
}

fn next_event(from: &mut impl BufRead, key: Option<&str>) -> Result<Event, Problem> {
    let mut line = Vec::new();
    loop {
        line.clear();
        match from.take(MAX_EVENT).read_until(b'\n', &mut line) {
            Ok(0) => return Ok(Event::End),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::TimedOut => {
                return Ok(Event::Broken(Problem::TimedOut));
            }
            Err(_) => return Ok(Event::Broken(Problem::CutOff)),
        }
        let text = String::from_utf8_lossy(&line);
        let Some(data) = text.trim().strip_prefix("data:").map(str::trim) else {
            continue; // Blank lines, comments, and event names.
        };
        if data == "[DONE]" {
            return Ok(Event::Done);
        }
        let Ok(value) = serde_json::from_str::<Value>(data) else {
            continue;
        };
        if value.get("error").is_some_and(|error| !error.is_null()) {
            let words = server_words(data).map(|words| tidy(&words, key));
            return Err(words.map_or(Problem::CutOff, Problem::Refused));
        }
        return Ok(Event::Chunk(value));
    }
}

/// Wait for the first sign that a reply is coming.
pub(crate) fn first_event(mut from: impl BufRead, key: Option<&str>) -> Result<(), Problem> {
    loop {
        match next_event(&mut from, key)? {
            Event::Chunk(value) if value.get("choices").is_some() => return Ok(()),
            Event::Chunk(_) => {}
            Event::Done | Event::End => return Err(Problem::WrongAddress),
            Event::Broken(problem) => return Err(problem),
        }
    }
}

/// Read a streamed reply, passing on text as it arrives. Returns the tools it calls, which only
/// count if tools were sent.
pub(crate) fn read_events(
    mut from: impl BufRead,
    key: Option<&str>,
    tools: bool,
    on_text: &mut dyn FnMut(&str),
) -> Result<Vec<ToolCall>, Problem> {
    let mut reply = Written::default();
    let (mut finished, mut cut) = (false, false);
    while reply.whole.len() <= MAX_REPLY {
        let value = match next_event(&mut from, key)? {
            Event::Chunk(value) => value,
            Event::Done => return reply.finish(cut, key, on_text),
            Event::End | Event::Broken(_) if finished => return reply.finish(cut, key, on_text),
            Event::End => return Err(Problem::CutOff),
            Event::Broken(problem) => return Err(problem),
        };
        let choice = &value["choices"][0];
        if let Some(text) = choice["delta"]["content"].as_str() {
            reply.push(text, on_text);
        }
        if tools {
            reply.calls.add(&choice["delta"]["tool_calls"], false)?;
        }
        // Some servers send an empty reason with every piece.
        let reason = choice["finish_reason"].as_str();
        finished |= reason.is_some_and(|reason| !reason.is_empty());
        cut |= choice["finish_reason"] == "length";
    }
    // Too long to go on reading.
    reply.finish(true, key, on_text)
}

/// Read a reply from a server that answers in one piece.
pub(crate) fn read_whole(
    body: &str,
    key: Option<&str>,
    tools: bool,
    on_text: &mut dyn FnMut(&str),
) -> Result<Vec<ToolCall>, Problem> {
    let value: Value = serde_json::from_str(body).map_err(|_| Problem::WrongAddress)?;
    let choice = &value["choices"][0];
    let message = choice.get("message");
    let message = message.ok_or(Problem::WrongAddress)?;
    let mut reply = Written::default();
    reply.push(message["content"].as_str().unwrap_or_default(), on_text);
    if tools {
        reply.calls.add(&message["tool_calls"], true)?;
    }
    reply.finish(choice["finish_reason"] == "length", key, on_text)
}

/// The tool calls of a reply, as far as they have arrived.
#[derive(Default)]
struct Calls(Vec<Partial>);

#[derive(Default)]
struct Partial {
    index: Option<u64>,
    id: String,
    name: String,
    arguments: String,
}

impl Calls {
    /// Take in a `tool_calls` list: pieces of calls in a stream, or with `whole`, a call each.
    fn add(&mut self, pieces: &Value, whole: bool) -> Result<(), Problem> {
        for piece in pieces.as_array().into_iter().flatten() {
            let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
            let (id, name) = (text(&piece["id"]), text(&piece["function"]["name"]));
            // Some servers send the arguments as JSON rather than as text holding it.
            let arguments = match &piece["function"]["arguments"] {
                Value::String(text) => text.clone(),
                Value::Null => String::new(),
                value => value.to_string(),
            };
            if id.len() > MAX_LABEL || name.len() > MAX_LABEL {
                return Err(Problem::CutOff);
            }
            if id.is_empty() && name.is_empty() && arguments.is_empty() {
                continue;
            }
            let index = piece["index"].as_u64();
            let started = if whole {
                None
            } else {
                self.belongs(index, &id, &name)
            };
            let at = match started {
                Some(at) => at,
                None if self.0.len() < MAX_CALLS => {
                    self.0.push(Partial {
                        index,
                        ..Partial::default()
                    });
                    self.0.len() - 1
                }
                None => return Err(Problem::CutOff),
            };
            let held: usize = self.0.iter().map(|call| call.arguments.len()).sum();
            if held + arguments.len() > MAX_ARGUMENTS {
                return Err(Problem::CutOff);
            }
            let call = &mut self.0[at];
            if call.id.is_empty() {
                call.id = id;
            }
            if call.name.is_empty() {
                call.name = name;
            }
            call.arguments.push_str(&arguments);
        }
        Ok(())
    }

    /// The call a streamed piece goes on with, or `None` if it starts another.
    fn belongs(&self, index: Option<u64>, id: &str, name: &str) -> Option<usize> {
        let last = self.0.len().checked_sub(1);
        let at = if index.is_some() {
            self.0.iter().rposition(|call| call.index == index)?
        } else if name.is_empty() {
            let same = |call: &Partial| !id.is_empty() && call.id == id;
            self.0.iter().rposition(same).or(last)?
        } else {
            // Without numbers, a name starts a call unless the last one still needs it.
            last.filter(|&at| self.0[at].name.is_empty())?
        };
        // Some servers number all calls alike, so a name with a new id starts another too.
        let held = &self.0[at].id;
        let other = !name.is_empty() && !id.is_empty() && !held.is_empty() && held != id;
        (!other).then_some(at)
    }

    /// The finished calls, each with an id of its own and none holding a secret key.
    fn finish(self, key: Option<&str>) -> Vec<ToolCall> {
        let key = key.filter(|key| key.len() >= MIN_SECRET);
        let masked = |text: String| match key {
            Some(key) => text.replace(key, MASK),
            None => text,
        };
        let mut calls: Vec<ToolCall> = Vec::new();
        for call in self.0.into_iter().filter(|call| !call.name.is_empty()) {
            let taken = |id: &str| calls.iter().any(|call| call.id == id);
            let mut id = masked(call.id);
            let mut number = calls.len();
            while id.is_empty() || taken(&id) {
                number += 1;
                id = format!("call_{number}");
            }
            let mut arguments = match key {
                Some(key) => mask_arguments(call.arguments, key),
                None => call.arguments,
            };
            if arguments.is_empty() {
                arguments.push_str("{}");
            }
            calls.push(ToolCall {
                id,
                name: masked(call.name),
                arguments,
            });
        }
        calls
    }
}

/// Take the key out of a call's arguments, which stay JSON if they were.
fn mask_arguments(arguments: String, key: &str) -> String {
    // The key as it looks inside a JSON string.
    let quoted = Value::from(key).to_string();
    let escaped = &quoted[1..quoted.len() - 1];
    let holds = |text: &str| text.contains(key) || text.contains(escaped);
    let Ok(mut value) = serde_json::from_str::<Value>(&arguments) else {
        return arguments.replace(key, MASK).replace(escaped, MASK);
    };
    // Looking inside finds the key however it was escaped.
    if !mask_strings(&mut value, key) && !holds(&arguments) {
        return arguments;
    }
    let written = value.to_string();
    if holds(&written) {
        // It is part of the JSON itself, a number for instance.
        "{}".to_string()
    } else {
        written
    }
}

/// Mask the key in every string of `value`, names included. Returns whether it was there.
fn mask_strings(value: &mut Value, key: &str) -> bool {
    let mut found = false;
    match value {
        Value::String(text) if text.contains(key) => {
            *text = text.replace(key, MASK);
            found = true;
        }
        Value::Array(items) => {
            for item in items {
                found |= mask_strings(item, key);
            }
        }
        Value::Object(fields) => {
            for (mut name, mut field) in std::mem::take(fields) {
                found |= mask_strings(&mut field, key);
                if name.contains(key) {
                    name = name.replace(key, MASK);
                    found = true;
                }
                fields.insert(name, field);
            }
        }
        _ => {}
    }
    found
}

/// The reply so far, and how much of it has been passed on.
#[derive(Default)]
struct Written {
    whole: String,
    sent: usize,
    calls: Calls,
}

impl Written {
    fn push(&mut self, text: &str, on_text: &mut dyn FnMut(&str)) {
        self.whole.push_str(text);
        let start = self.answer_start(false);
        self.pass_on(start, on_text);
    }

    /// End the reply. `cut` says that it stopped short, so a call may be only half here.
    fn finish(
        mut self,
        cut: bool,
        key: Option<&str>,
        on_text: &mut dyn FnMut(&str),
    ) -> Result<Vec<ToolCall>, Problem> {
        let start = self.answer_start(true);
        self.pass_on(start, on_text);
        if cut && !self.calls.0.is_empty() {
            return Err(Problem::CutOff);
        }
        let calls = self.calls.finish(key);
        if self.sent == 0 && calls.is_empty() {
            return Err(Problem::Empty);
        }
        Ok(calls)
    }

    fn pass_on(&mut self, start: Option<usize>, on_text: &mut dyn FnMut(&str)) {
        if let Some(start) = start {
            let from = self.sent.max(start);
            if from < self.whole.len() {
                on_text(&self.whole[from..]);
                self.sent = self.whole.len();
            }
        }
    }

    /// Where the visible answer starts, once that is known. Skips leading space and one block of
    /// reasoning, which some local models write into the reply itself.
    fn answer_start(&self, complete: bool) -> Option<usize> {
        if self.sent > 0 {
            return Some(self.sent);
        }
        let text = self.whole.trim_start();
        let mut start = self.whole.len() - text.len();
        if let Some(thoughts) = text.strip_prefix(THINK) {
            let end = thoughts.find(THINK_END)?;
            start += THINK.len() + end + THINK_END.len();
            let rest = &self.whole[start..];
            start += rest.len() - rest.trim_start().len();
        } else if !complete && THINK.starts_with(text) {
            return None; // Could still turn out to be reasoning.
        }
        (start < self.whole.len()).then_some(start)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn read(events: &str) -> (Vec<String>, Result<(), Problem>) {
        let (parts, result) = read_with_tools(events);
        (parts, result.map(|_| ()))
    }

    fn read_with_tools(events: &str) -> (Vec<String>, Result<Vec<ToolCall>, Problem>) {
        let mut parts = Vec::new();
        let result = read_events(events.as_bytes(), Some("sk-1"), true, &mut |text| {
            parts.push(text.to_string());
        });
        (parts, result)
    }

    /// A streamed piece of one or more calls.
    fn calls(calls: &Value) -> String {
        let chunk = json!({"choices": [{"delta": {"tool_calls": calls}}]});
        format!("data: {chunk}\n\n")
    }

    fn call(id: &str, name: &str, arguments: &str) -> ToolCall {
        ToolCall {
            id: id.to_string(),
            name: name.to_string(),
            arguments: arguments.to_string(),
        }
    }

    const CALLED: &str =
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n";

    #[test]
    fn a_call_arrives_in_pieces() {
        let events = [
            calls(&json!([{"index": 0, "id": "a", "type": "function",
                "function": {"name": "look", "arguments": "{\"at\":\"th"}}])),
            calls(&json!([{"index": 1, "id": "b", "function": {"name": "wait", "arguments": ""}}])),
            calls(&json!([{"index": 0, "function": {"arguments": "e \\\"to"}}])),
            calls(&json!([{"index": 1, "function": {"arguments": "{}"}}])),
            calls(&json!([{"index": 0, "function": {"arguments": "p\\\"\"}"}}])),
        ];
        let (parts, result) = read_with_tools(&(events.concat() + CALLED));
        assert!(parts.is_empty());
        assert_eq!(
            result,
            Ok(vec![
                call("a", "look", "{\"at\":\"the \\\"top\\\"\"}"),
                call("b", "wait", "{}"),
            ])
        );
    }

    #[test]
    fn calls_without_index_or_id_still_work() {
        let events = [
            calls(&json!([{"function": {"name": "look", "arguments": "{\"n\":"}}])),
            calls(&json!([{"function": {"arguments": "1}"}}])),
            calls(&json!([{"function": {"name": "wait"}}])),
        ];
        // Some servers say they stopped although they called.
        let stopped = "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n";
        assert_eq!(
            read_with_tools(&(events.concat() + stopped)).1,
            Ok(vec![
                call("call_1", "look", "{\"n\":1}"),
                call("call_2", "wait", "{}")
            ])
        );
        // Some number every call 0, or give two the same id.
        let events = [
            calls(&json!([{"index": 0, "id": "a", "function": {"name": "look"}}])),
            calls(&json!([{"index": 0, "id": "b", "function": {"name": "wait"}}])),
            calls(&json!([{"index": 1, "id": "a", "function": {"name": "find"}}])),
        ];
        assert_eq!(
            read_with_tools(&(events.concat() + CALLED)).1,
            Ok(vec![
                call("a", "look", "{}"),
                call("b", "wait", "{}"),
                call("call_3", "find", "{}"),
            ])
        );
    }

    /// A connection that breaks after `events`.
    fn read_until_it_breaks(
        events: &str,
        kind: std::io::ErrorKind,
    ) -> Result<Vec<ToolCall>, Problem> {
        struct Broken(std::io::ErrorKind);
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(self.0.into())
            }
        }
        let from = std::io::BufReader::new(events.as_bytes().chain(Broken(kind)));
        read_events(from, None, true, &mut |_| {})
    }

    #[test]
    fn a_finished_reply_counts_even_if_the_connection_breaks_afterwards() {
        use std::io::ErrorKind::{ConnectionReset, TimedOut};
        let look = calls(&json!([{"index": 0, "id": "a", "function": {"name": "look"}}]));
        let ends = |reason: &Value| {
            let chunk = json!({"choices": [{"delta": {}, "finish_reason": reason}]});
            format!("{look}data: {chunk}\n\n")
        };
        let kinds = [
            (ConnectionReset, Problem::CutOff),
            (TimedOut, Problem::TimedOut),
        ];
        for (kind, problem) in kinds {
            assert_eq!(
                read_until_it_breaks(&ends(&json!("tool_calls")), kind),
                Ok(vec![call("a", "look", "{}")])
            );
            // Too long, so the call can be only half here.
            assert_eq!(
                read_until_it_breaks(&ends(&json!("length")), kind),
                Err(Problem::CutOff)
            );
            // Some servers send an empty reason all along.
            for reason in [json!(""), Value::Null] {
                let result = read_until_it_breaks(&ends(&reason), kind);
                assert_eq!(result, Err(problem.clone()), "{reason}");
            }
        }
        assert_eq!(read_with_tools(&ends(&json!(""))).1, Err(Problem::CutOff));
        // What the server itself says went wrong still does.
        let failed = ends(&json!("stop")) + "data: {\"error\":{\"message\":\"broken\"}}\n\n";
        assert!(read_with_tools(&failed).1.is_err());
    }

    #[test]
    fn a_reply_may_be_only_a_call() {
        let only = calls(&json!([{"index": 0, "id": "a", "function": {"name": "look"}}]));
        let events = says("<think>hmm</think>") + &only + CALLED;
        assert_eq!(
            read_with_tools(&events),
            (Vec::new(), Ok(vec![call("a", "look", "{}")]))
        );
        // A call that names nothing is no call.
        let nameless = calls(&json!([{"index": 0, "function": {"arguments": "{}"}}]));
        assert_eq!(read(&(nameless + CALLED)).1, Err(Problem::Empty));
        // Without tools sent, calls mean nothing.
        let ignored = read_events((only + CALLED).as_bytes(), None, false, &mut |_| {});
        assert_eq!(ignored, Err(Problem::Empty));
    }

    #[test]
    fn calls_are_limited_while_they_arrive() {
        // None of these streams is finished, so the limit is what ends them early.
        let one = |index: usize| calls(&json!([{"index": index, "function": {"name": "look"}}]));
        let many = |count| (0..count).map(one).collect::<String>() + "data: [DONE]\n";
        assert_eq!(
            read_with_tools(&many(16)).1.map(|calls| calls.len()),
            Ok(16)
        );
        let endless = (0..17).map(one).collect::<String>() + "data: not read";
        assert_eq!(read_with_tools(&endless).1, Err(Problem::CutOff));

        let long = |length: usize| {
            let piece = "a".repeat(length);
            calls(&json!([{"index": 0, "function": {"name": "look", "arguments": piece}}]))
        };
        let full = long(32 * 1024) + &long(32 * 1024);
        assert!(
            read_with_tools(&(full.clone() + "data: [DONE]\n"))
                .1
                .is_ok()
        );
        assert_eq!(read_with_tools(&(full + &long(1))).1, Err(Problem::CutOff));

        // The limit is on all calls together, and holds for whole replies too.
        let sized =
            |length: usize| json!({"function": {"name": "look", "arguments": "a".repeat(length)}});
        let two = |length| json!([sized(32 * 1024), sized(length)]);
        let split = calls(&json!([{"index": 0, "function": sized(32 * 1024)["function"]}]))
            + &calls(&json!([{"index": 1, "function": sized(32 * 1024 + 1)["function"]}]));
        assert_eq!(read_with_tools(&split).1, Err(Problem::CutOff));
        let read_two = |calls: &Value| {
            let read = read_whole(&whole(calls, "tool_calls"), None, true, &mut |_| {});
            read.map(|calls| calls.len())
        };
        assert_eq!(read_two(&two(32 * 1024)), Ok(2));
        assert_eq!(read_two(&two(32 * 1024 + 1)), Err(Problem::CutOff));
        let calls_of = |count| Value::Array(vec![sized(1); count]);
        assert_eq!(read_two(&calls_of(16)), Ok(16));
        assert_eq!(read_two(&calls_of(17)), Err(Problem::CutOff));

        let name = "n".repeat(257);
        let named = calls(&json!([{"index": 0, "function": {"name": name}}]));
        assert_eq!(read_with_tools(&named).1, Err(Problem::CutOff));
        // Nonsense is skipped.
        let odd = calls(&json!("x")) + &calls(&json!([1, {"function": {"name": 2}}])) + &says("Hi");
        assert_eq!(read_with_tools(&(odd + "data: [DONE]\n")).1, Ok(Vec::new()));
    }

    fn says(text: &str) -> String {
        let chunk = serde_json::json!({"choices": [{"delta": {"content": text}}]});
        format!("data: {chunk}\n\n")
    }

    /// A whole reply making these calls, and why the server says it ended.
    fn whole(calls: &Value, finish: &str) -> String {
        let message = json!({"content": null, "tool_calls": calls});
        json!({"choices": [{"message": message, "finish_reason": finish}]}).to_string()
    }

    fn arguments(call: &ToolCall) -> Value {
        serde_json::from_str(&call.arguments).expect("still JSON")
    }

    fn read_keyed(events: &str, key: &str) -> Vec<ToolCall> {
        let read = read_events(events.as_bytes(), Some(key), true, &mut |_| {});
        read.expect("calls")
    }

    /// One `start_task` call that says `word`, streamed and whole, read with `word` as the key.
    fn saying_the_key(word: &str) -> [(ToolCall, ToolCall); 2] {
        let id = format!("id_{word}");
        let name = format!("start_task_{word}");
        let arguments = json!({"job": format!("test the next task with {word}"), word: 1});
        let arguments = arguments.to_string();
        let sent = call(&id, &name, &arguments);
        let function = json!({"name": name, "arguments": arguments});
        let pieces = json!([{"index": 0, "id": id, "function": function}]);
        let streamed = read_keyed(&(calls(&pieces) + CALLED), word).remove(0);
        let body = whole(&pieces, "tool_calls");
        let answered = read_whole(&body, Some(word), true, &mut |_| {});
        let answered = answered.expect("calls").remove(0);
        [(streamed, sent.clone()), (answered, sent)]
    }

    #[test]
    fn placeholder_keys_leave_calls_alone() {
        // What people with a local server type where a key is asked for.
        for word in [
            "x",
            "task",
            "none",
            "test",
            "ollama",
            "lm-studio",
            "elevenchars",
        ] {
            for (read, sent) in saying_the_key(word) {
                assert_eq!(read, sent, "{word}");
            }
        }
        for (read, sent) in saying_the_key("twelve-chars") {
            assert_ne!(read, sent);
            assert!(!format!("{read:?}").contains("twelve-chars"), "{read:?}");
        }
    }

    #[test]
    fn the_key_is_masked_in_calls() {
        const KEY: &str = "sk-abcdef123456";
        let piece = |id: &str, name: &str, arguments: &str| {
            let function = json!({"name": name, "arguments": arguments});
            calls(&json!([{"index": 0, "id": id, "function": function}]))
        };
        // Split across pieces, and written with an escape.
        let events = [
            piece(KEY, &format!("go_{KEY}"), "{\"a\":\"s"),
            piece(
                "",
                "",
                "k-abcdef123456\",\"b\":[\"sk\\u002dabcdef123456\"],\"sk-abcdef123456\":2}",
            ),
        ];
        let found = read_keyed(&(events.concat() + CALLED), KEY);
        assert_eq!(
            (found[0].id.as_str(), found[0].name.as_str()),
            ("•••", "go_•••")
        );
        assert_eq!(
            arguments(&found[0]),
            json!({"a": "•••", "b": ["•••"], "•••": 2})
        );
        // Broken arguments are masked as they are written.
        let broken = piece("a", "go", &format!("{{{KEY}")) + CALLED;
        let found = read_keyed(&broken, KEY);
        assert_eq!(found[0].arguments, "{•••");
        // A key with characters that JSON escapes.
        let key = "a\"b\\c\"d\\efgh";
        for sent in [json!({"k": key}).to_string(), format!("{{{}", json!(key))] {
            let events = piece("a", "go", &sent) + CALLED;
            let found = read_keyed(&events, key).remove(0).arguments;
            assert!(
                found.contains("•••") && !found.contains("a\\\"b"),
                "{found}"
            );
        }
        // A key that is not inside a string can't be masked in place.
        let events = piece("a", "go", "{\"n\":123456789012}") + CALLED;
        assert_eq!(read_keyed(&events, "123456789012")[0].arguments, "{}");
        // Arguments without the key stay as they were written.
        let events = piece("a", "go", "{ \"z\": 1, \"a\": 2 }") + CALLED;
        let found = read_keyed(&events, KEY);
        assert_eq!(found[0].arguments, "{ \"z\": 1, \"a\": 2 }");
    }

    #[test]
    fn arguments_sent_as_objects_are_kept() {
        let sent = json!([{"id": "a", "function": {"name": "look", "arguments": {"n": 1}}}]);
        let kept = Ok(vec![call("a", "look", "{\"n\":1}")]);
        assert_eq!(read_with_tools(&(calls(&sent) + CALLED)).1, kept);
        assert_eq!(
            read_whole(&whole(&sent, "tool_calls"), None, true, &mut |_| {}),
            kept
        );
        let big = json!([{"function": {"name": "look",
            "arguments": {"n": "a".repeat(64 * 1024)}}}]);
        assert_eq!(read_with_tools(&calls(&big)).1, Err(Problem::CutOff));
    }

    #[test]
    fn calls_sharing_an_id_stay_apart() {
        let one = |arguments: &str| json!({"id": "a", "function": {"name": "look", "arguments": arguments}});
        let two = json!([one("{\"n\":1}"), one("{\"n\":2}")]);
        let apart = Ok(vec![
            call("a", "look", "{\"n\":1}"),
            call("call_2", "look", "{\"n\":2}"),
        ]);
        assert_eq!(
            read_whole(&whole(&two, "tool_calls"), None, true, &mut |_| {}),
            apart
        );
        let events = calls(&json!([one("{\"n\":1}")])) + &calls(&json!([one("{\"n\":2}")]));
        assert_eq!(read_with_tools(&(events + CALLED)).1, apart);
        // An id repeated without a name goes on with its call.
        let events = [
            calls(&json!([one("{\"n\":")])),
            calls(&json!([{"id": "b", "function": {"name": "wait"}}])),
            calls(&json!([{"id": "a", "function": {"arguments": "1}"}}])),
        ];
        assert_eq!(
            read_with_tools(&(events.concat() + CALLED)).1,
            Ok(vec![
                call("a", "look", "{\"n\":1}"),
                call("b", "wait", "{}")
            ])
        );
    }

    #[test]
    fn only_a_name_starts_another_call() {
        for index in [json!(0), Value::Null] {
            let events = [
                calls(&json!([{"index": index, "id": "a",
                    "function": {"name": "look", "arguments": "{\"n\":"}}])),
                calls(&json!([{"index": index, "id": "b", "function": {"arguments": "1}"}}])),
            ];
            assert_eq!(
                read_with_tools(&(events.concat() + CALLED)).1,
                Ok(vec![call("a", "look", "{\"n\":1}")])
            );
        }
    }

    #[test]
    fn a_reply_cut_short_yields_no_call() {
        let named = json!([{"index": 0, "id": "a", "function": {"name": "look"}}]);
        let length = "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"length\"}]}\n\n";
        for end in ["", "data: [DONE]\n"] {
            let events = says("Hm") + &calls(&named) + length + end;
            assert_eq!(read_with_tools(&events).1, Err(Problem::CutOff));
        }
        let body = whole(&named, "length");
        assert_eq!(
            read_whole(&body, None, true, &mut |_| {}),
            Err(Problem::CutOff)
        );
        // Text that was cut short is still an answer.
        assert_eq!(read(&(says("Half") + length)).1, Ok(()));
    }

    #[test]
    fn text_is_passed_on_piece_by_piece() {
        let events = format!(
            ": keep-alive\r\n\r\ndata:{{\"choices\":[]}}\n\n{}{}data: [DONE]\n\n",
            says("Hel"),
            says("lo ☺")
        );
        let (parts, result) = read(&events);
        assert_eq!(parts, ["Hel", "lo ☺"]);
        assert_eq!(result, Ok(()));
    }

    #[test]
    fn a_reply_that_just_ends_was_cut_off() {
        let (parts, result) = read(&says("Half an"));
        assert_eq!(parts, ["Half an"]);
        assert_eq!(result, Err(Problem::CutOff));
        // Some servers leave out `[DONE]` but do say they finished.
        let end = "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n";
        assert_eq!(read(&format!("{}{end}", says("All"))).1, Ok(()));
    }

    #[test]
    fn errors_inside_a_reply_are_reported_without_the_key() {
        let (_, result) = read("data: {\"error\":{\"message\":\"no sk-1 here\"}}\n\n");
        assert_eq!(result, Err(Problem::Refused("no ••• here".to_string())));
    }

    #[test]
    fn reasoning_is_not_shown() {
        let events = ["\n<th", "ink>hmm", "</thi", "nk>\n\n", "Yes", " <think>"];
        let events: String = events.into_iter().map(says).collect();
        let (parts, result) = read(&(events + "data: [DONE]\n"));
        assert_eq!(parts.concat(), "Yes <think>");
        assert_eq!(result, Ok(()));

        let (parts, _) = read(&(says("<") + &says("b") + "data: [DONE]\n"));
        assert_eq!(parts.concat(), "<b");
        assert_eq!(read(&(says("<") + "data: [DONE]\n")).0, ["<"]);
        assert_eq!(
            read(&(says("<think>only this") + "data: [DONE]\n")),
            (Vec::new(), Err(Problem::Empty))
        );
    }

    #[test]
    fn one_piece_answers_work_too() {
        let mut text = String::new();
        let body = r#"{"choices":[{"message":{"content":"Hi"}}]}"#;
        let result = read_whole(body, None, true, &mut |part| text += part);
        assert_eq!(result, Ok(Vec::new()));
        assert_eq!(text, "Hi");
        let result = read_whole("{}", None, true, &mut |_| {});
        assert_eq!(result, Err(Problem::WrongAddress));
    }

    #[test]
    fn one_piece_answers_can_call_too() {
        let body = json!({"choices": [{"message": {"content": null, "tool_calls": [
            {"id": "a", "type": "function", "function": {"name": "look", "arguments": "{\"n\":1}"}},
            {"function": {"name": "wait", "arguments": "{}"}},
        ]}}]});
        assert_eq!(
            read_whole(&body.to_string(), None, true, &mut |_| {}),
            Ok(vec![
                call("a", "look", "{\"n\":1}"),
                call("call_2", "wait", "{}")
            ])
        );
    }
}
