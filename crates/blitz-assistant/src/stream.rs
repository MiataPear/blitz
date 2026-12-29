//! Reading replies: server-sent events, one-piece answers, and hidden reasoning.

use std::io::{BufRead, Read};

use serde_json::Value;

use crate::problem::{Problem, server_words, tidy};

/// Longest event accepted, and longest reply kept.
const MAX_EVENT: u64 = 1024 * 1024;
const MAX_REPLY: usize = 512 * 1024;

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

/// Read a streamed reply, passing on text as it arrives.
pub(crate) fn read_events(
    mut from: impl BufRead,
    key: Option<&str>,
    on_text: &mut dyn FnMut(&str),
) -> Result<(), Problem> {
    let mut reply = Reply::default();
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
        finished |= choice["finish_reason"].is_string();
    }
    reply.finish(on_text)
}

/// Read a reply from a server that answers in one piece.
pub(crate) fn read_whole(body: &str, on_text: &mut dyn FnMut(&str)) -> Result<(), Problem> {
    let value: Value = serde_json::from_str(body).map_err(|_| Problem::WrongAddress)?;
    let message = value["choices"][0].get("message");
    let message = message.ok_or(Problem::WrongAddress)?;
    let mut reply = Reply::default();
    reply.push(message["content"].as_str().unwrap_or_default(), on_text);
    reply.finish(on_text)
}

/// The reply so far, and how much of it has been passed on.
#[derive(Default)]
struct Reply {
    whole: String,
    sent: usize,
}

impl Reply {
    fn push(&mut self, text: &str, on_text: &mut dyn FnMut(&str)) {
        self.whole.push_str(text);
        let start = self.answer_start(false);
        self.pass_on(start, on_text);
    }

    fn finish(mut self, on_text: &mut dyn FnMut(&str)) -> Result<(), Problem> {
        let start = self.answer_start(true);
        self.pass_on(start, on_text);
        if self.sent == 0 {
            return Err(Problem::Empty);
        }
        Ok(())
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
    use super::*;

    fn read(events: &str) -> (Vec<String>, Result<(), Problem>) {
        let mut parts = Vec::new();
        let result = read_events(events.as_bytes(), Some("sk-1"), &mut |text| {
            parts.push(text.to_string());
        });
        (parts, result)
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
        assert_eq!(read_whole(body, &mut |part| text += part), Ok(()));
        assert_eq!(text, "Hi");
        assert_eq!(read_whole("{}", &mut |_| {}), Err(Problem::WrongAddress));
    }
}
