//! Reading replies: server-sent events, one-piece answers, hidden reasoning, and tool calls.

use std::io::{BufRead, Read};

use serde_json::Value;

use crate::ToolCall;
use crate::problem::{Problem, server_words, tidy};

/// Longest event accepted, and longest reply kept.
const MAX_EVENT: u64 = 1024 * 1024;
const MAX_REPLY: usize = 512 * 1024;
/// Most tool calls in one reply, the most their arguments may hold together, and the longest name
/// or id.
const MAX_CALLS: usize = 16;
const MAX_ARGUMENTS: usize = 64 * 1024;
const MAX_LABEL: usize = 256;

const THINK: &str = "<think>";
const THINK_END: &str = "</think>";

/// One line of a streamed reply.
enum Event {
    Chunk(Value),
    /// The server said the reply is complete.
    Done,
    /// The stream ended.
    End,
}

fn next_event(from: &mut impl BufRead, key: Option<&str>) -> Result<Event, Problem> {
    let mut line = Vec::new();
    loop {
        line.clear();
        match from.take(MAX_EVENT).read_until(b'\n', &mut line) {
            Ok(0) => return Ok(Event::End),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::TimedOut => {
                return Err(Problem::TimedOut);
            }
            Err(_) => return Err(Problem::CutOff),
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
    let mut finished = false;
    while reply.whole.len() <= MAX_REPLY {
        let value = match next_event(&mut from, key)? {
            Event::Chunk(value) => value,
            Event::Done => return reply.finish(on_text),
            Event::End if finished => return reply.finish(on_text),
            Event::End => return Err(Problem::CutOff),
        };
        let choice = &value["choices"][0];
        if let Some(text) = choice["delta"]["content"].as_str() {
            reply.push(text, on_text);
        }
        if tools {
            reply.calls.add(&choice["delta"]["tool_calls"])?;
        }
        finished |= choice["finish_reason"].is_string();
    }
    // Too long to go on reading, so a call may be only half here.
    if reply.calls.0.is_empty() {
        reply.finish(on_text)
    } else {
        Err(Problem::CutOff)
    }
}

/// Read a reply from a server that answers in one piece.
pub(crate) fn read_whole(
    body: &str,
    tools: bool,
    on_text: &mut dyn FnMut(&str),
) -> Result<Vec<ToolCall>, Problem> {
    let value: Value = serde_json::from_str(body).map_err(|_| Problem::WrongAddress)?;
    let message = value["choices"][0].get("message");
    let message = message.ok_or(Problem::WrongAddress)?;
    let mut reply = Written::default();
    reply.push(message["content"].as_str().unwrap_or_default(), on_text);
    if tools {
        reply.calls.add(&message["tool_calls"])?;
    }
    reply.finish(on_text)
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
    /// Take in a `tool_calls` list: pieces of calls in a stream, or whole ones.
    fn add(&mut self, pieces: &Value) -> Result<(), Problem> {
        for piece in pieces.as_array().into_iter().flatten() {
            let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
            let (id, name) = (text(&piece["id"]), text(&piece["function"]["name"]));
            let arguments = piece["function"]["arguments"].as_str().unwrap_or_default();
            if id.len() > MAX_LABEL || name.len() > MAX_LABEL {
                return Err(Problem::CutOff);
            }
            if id.is_empty() && name.is_empty() && arguments.is_empty() {
                continue;
            }
            let index = piece["index"].as_u64();
            let at = match self.belongs(index, &id, &name) {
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
            call.arguments.push_str(arguments);
        }
        Ok(())
    }

    /// The call a piece goes on with, or `None` if it starts another.
    fn belongs(&self, index: Option<u64>, id: &str, name: &str) -> Option<usize> {
        // A different id means a different call, even where a server numbers them all alike.
        let may_be = |call: &Partial| id.is_empty() || call.id.is_empty() || call.id == id;
        if index.is_some() {
            let at = self.0.iter().rposition(|call| call.index == index)?;
            return may_be(&self.0[at]).then_some(at);
        }
        // Without numbers, a new id or name starts a call, and anything else goes on the last.
        if !id.is_empty() {
            return self.0.iter().position(|call| call.id == id);
        }
        let last = self.0.len().checked_sub(1)?;
        (name.is_empty() || self.0[last].name.is_empty()).then_some(last)
    }

    /// The finished calls, each with an id of its own.
    fn finish(self) -> Vec<ToolCall> {
        let mut calls: Vec<ToolCall> = Vec::new();
        for call in self.0.into_iter().filter(|call| !call.name.is_empty()) {
            let taken = |id: &str| calls.iter().any(|call| call.id == id);
            let mut id = call.id;
            let mut number = calls.len();
            while id.is_empty() || taken(&id) {
                number += 1;
                id = format!("call_{number}");
            }
            let mut arguments = call.arguments;
            if arguments.is_empty() {
                arguments.push_str("{}");
            }
            calls.push(ToolCall {
                id,
                name: call.name,
                arguments,
            });
        }
        calls
    }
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

    fn finish(mut self, on_text: &mut dyn FnMut(&str)) -> Result<Vec<ToolCall>, Problem> {
        let start = self.answer_start(true);
        self.pass_on(start, on_text);
        let calls = self.calls.finish();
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
        let result = read_whole(body, true, &mut |part| text += part);
        assert_eq!(result, Ok(Vec::new()));
        assert_eq!(text, "Hi");
        let result = read_whole("{}", true, &mut |_| {});
        assert_eq!(result, Err(Problem::WrongAddress));
    }

    #[test]
    fn one_piece_answers_can_call_too() {
        let body = json!({"choices": [{"message": {"content": null, "tool_calls": [
            {"id": "a", "type": "function", "function": {"name": "look", "arguments": "{\"n\":1}"}},
            {"function": {"name": "wait", "arguments": "{}"}},
        ]}}]});
        assert_eq!(
            read_whole(&body.to_string(), true, &mut |_| {}),
            Ok(vec![
                call("a", "look", "{\"n\":1}"),
                call("call_2", "wait", "{}")
            ])
        );
    }
}
