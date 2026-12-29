//! What can go wrong, in words people can act on.

use crate::endpoint::AddressProblem;

/// Longest explanation shown from a server.
const MAX_WORDS: usize = 240;

/// How servers say that a chat no longer fits in the model.
const TOO_LONG: [&str; 4] = [
    "context_length",
    "context length",
    "maximum context",
    "too long",
];

/// How servers say that the model made a call they couldn't use.
const BAD_CALL: [&str; 6] = [
    "failed_generation",
    "tool_use_failed",
    "invalid tool call",
    "failed to call a function",
    "failed to parse tool call",
    "tool call validation failed",
];

/// What the key is replaced with wherever a server repeats it.
pub(crate) const MASK: &str = "•••";

/// Why a request failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    Address(AddressProblem),
    /// The model field is empty and the server lists several, or none.
    ModelMissing(Vec<String>),
    /// The saved key is gone or could not be read.
    KeyMissing,
    KeyRefused,
    Unreachable,
    /// The server's certificate can't be trusted.
    Untrusted,
    /// Something answered, but not an OpenAI-compatible API.
    WrongAddress,
    OutOfCredit,
    Busy,
    TooLong,
    /// The server refused the request, in its own words.
    Refused(String),
    ServerFailed(u16),
    TimedOut,
    /// The reply stopped before it was finished.
    CutOff,
    Empty,
}

impl Problem {
    #[must_use]
    pub const fn title(&self) -> &'static str {
        match self {
            Self::Address(_) => "Check the address",
            Self::ModelMissing(_) => "Which model?",
            Self::KeyMissing => "Your saved key is gone",
            Self::KeyRefused => "Your key was refused",
            Self::Unreachable => "Can’t reach your endpoint",
            Self::Untrusted => "The connection isn’t safe",
            Self::WrongAddress => "That isn’t a model endpoint",
            Self::OutOfCredit => "Your account is out of credit",
            Self::Busy => "Your endpoint is busy",
            Self::TooLong => "This chat is too long for the model",
            Self::Refused(_) => "Your endpoint refused the message",
            Self::ServerFailed(_) => "Your endpoint had a problem",
            Self::TimedOut => "No answer came",
            Self::CutOff => "The answer stopped halfway",
            Self::Empty => "The answer was empty",
        }
    }

    #[must_use]
    pub fn detail(&self) -> String {
        let text = match self {
            Self::Address(problem) => return problem.to_string(),
            Self::ModelMissing(models) if models.is_empty() => {
                "Type the model’s name. Your endpoint doesn’t list any."
            }
            Self::ModelMissing(models) => {
                let shown = models.iter().take(3).map(String::as_str);
                let shown = shown.collect::<Vec<_>>().join(", ");
                let more = if models.len() > 3 { ", and more" } else { "" };
                return format!("Type the model’s name. Your endpoint has {shown}{more}.");
            }
            Self::KeyMissing => "Blitz couldn’t find it on this PC. Enter it again to go on.",
            Self::KeyRefused => "Check that it is right and still active, then enter it again.",
            Self::Unreachable => {
                "Check the address, that the server is running, and your connection."
            }
            Self::Untrusted => {
                "This PC doesn’t trust the server’s certificate, so nothing was sent."
            }
            Self::WrongAddress => {
                "Something answered there, but not an OpenAI-compatible API. Check the address."
            }
            Self::OutOfCredit => "Add credit with your provider, then try again.",
            Self::Busy => "It is limiting requests. Try again in a moment.",
            Self::TooLong => "Start a new chat, or send a shorter message.",
            Self::Refused(words) => return format!("It said: {words}"),
            Self::ServerFailed(status) => {
                return format!("It answered with error {status}. Try again in a moment.");
            }
            Self::TimedOut => "Your endpoint took too long. Try again.",
            Self::CutOff => "The connection dropped. What arrived is still here.",
            Self::Empty => "The model finished without writing anything. Try again.",
        };
        text.to_string()
    }

    /// Whether the connection has to change before trying again can help.
    #[must_use]
    pub const fn needs_edit(&self) -> bool {
        matches!(
            self,
            Self::Address(_)
                | Self::ModelMissing(_)
                | Self::KeyMissing
                | Self::KeyRefused
                | Self::Untrusted
                | Self::WrongAddress
        )
    }

    /// Work out what an error answer means. `body` is what the server sent with it.
    pub(crate) fn from_answer(status: u16, body: &str, key: Option<&str>) -> Self {
        let words = server_words(body).map(|words| tidy(&words, key));
        let mentions = |parts: &[&str]| {
            let body = body.to_ascii_lowercase();
            parts.iter().any(|part| body.contains(part))
        };
        match status {
            401 => Self::KeyRefused,
            // Also used for models or regions an account can't use, so prefer the server's words.
            403 => words.map_or(Self::KeyRefused, Self::Refused),
            402 => Self::OutOfCredit,
            408 | 504 => Self::TimedOut,
            429 if mentions(&["insufficient_quota"]) => Self::OutOfCredit,
            429 => Self::Busy,
            400 | 413 | 422 if mentions(&TOO_LONG) => Self::TooLong,
            300..=399 | 405 => Self::WrongAddress,
            400..=499 => words.map_or(Self::WrongAddress, Self::Refused),
            _ => words.map_or(Self::ServerFailed(status), Self::Refused),
        }
    }

    pub(crate) fn from_transport(error: &ureq::Error) -> Self {
        match error {
            ureq::Error::Timeout(ureq::Timeout::Connect | ureq::Timeout::Resolve) => {
                Self::Unreachable
            }
            ureq::Error::Timeout(_) => Self::TimedOut,
            ureq::Error::Tls(_) | ureq::Error::NativeTls(_) | ureq::Error::TlsRequired => {
                Self::Untrusted
            }
            ureq::Error::Protocol(_) | ureq::Error::LargeResponseHeader(..) => Self::WrongAddress,
            _ => Self::Unreachable,
        }
    }
}

/// Whether an error answer may mean that the server can't use tools. One badly made call doesn't.
pub(crate) fn refuses_tools(status: u16, body: &str) -> bool {
    let too_long = Problem::from_answer(status, body, None) == Problem::TooLong;
    let body = body.to_ascii_lowercase();
    matches!(status, 400 | 404 | 422 | 501)
        && !too_long
        && !BAD_CALL.iter().any(|part| body.contains(part))
        && (body.contains("tool") || body.contains("function"))
}

/// The explanation inside an error answer. Servers use several shapes.
pub(crate) fn server_words(body: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    let error = value.get("error").unwrap_or(&value);
    let words = error
        .as_str()
        .or_else(|| error.get("message")?.as_str())
        .or_else(|| value.get("message")?.as_str())
        .or_else(|| value.get("detail")?.as_str())?;
    (!words.trim().is_empty()).then(|| words.to_string())
}

/// One short line without the key.
pub(crate) fn tidy(words: &str, key: Option<&str>) -> String {
    let mut words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some(key) = key {
        words = words.replace(key, MASK);
    }
    if words.chars().count() > MAX_WORDS {
        words = words.chars().take(MAX_WORDS).collect::<String>() + "…";
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_become_problems_people_can_act_on() {
        let problem = |status, body| Problem::from_answer(status, body, Some("sk-1"));
        assert_eq!(problem(401, ""), Problem::KeyRefused);
        assert_eq!(problem(404, "<html>"), Problem::WrongAddress);
        assert_eq!(
            problem(404, r#"{"error":{"message":"model  `x`\nnot found"}}"#),
            Problem::Refused("model `x` not found".to_string())
        );
        assert_eq!(
            problem(429, r#"{"error":{"code":"insufficient_quota"}}"#),
            Problem::OutOfCredit
        );
        assert_eq!(problem(429, ""), Problem::Busy);
        assert_eq!(
            problem(
                400,
                r#"{"error":{"message":"This model's maximum context length is 8"}}"#
            ),
            Problem::TooLong
        );
        assert_eq!(problem(503, "oops"), Problem::ServerFailed(503));
        assert_eq!(problem(302, ""), Problem::WrongAddress);
    }

    #[test]
    fn refusals_of_tools_are_told_apart() {
        let body = r#"{"error":"Tools are not supported by this model"}"#;
        for status in [400, 404, 422, 501] {
            assert!(refuses_tools(status, body));
        }
        assert!(refuses_tools(400, "unknown field: function"));
        assert!(!refuses_tools(401, body));
        assert!(!refuses_tools(500, body));
        assert!(!refuses_tools(400, r#"{"error":"model not found"}"#));
        // A call the model got wrong says nothing about what the server can do.
        for body in [
            r#"{"error":{"message":"Invalid tool call generated","failed_generation":"{"}}"#,
            r#"{"error":{"message":"Failed to call a function.","code":"tool_use_failed"}}"#,
            r#"{"error":"tool call validation failed: parameters did not match"}"#,
            r#"{"error":"Invalid tool call generated"}"#,
        ] {
            assert!(!refuses_tools(400, body), "{body}");
        }
        // A chat that is too long counts the tools too.
        let long = r#"{"error":"maximum context length is 8, you sent 9 in the functions"}"#;
        assert!(!refuses_tools(400, long));
    }

    #[test]
    fn a_server_cannot_echo_the_key_onto_the_screen() {
        let body = r#"{"error":"bad key sk-1"}"#;
        let shown = Problem::from_answer(400, body, Some("sk-1")).detail();
        assert_eq!(shown, "It said: bad key •••");
        assert!(tidy(&"a".repeat(1000), None).chars().count() <= MAX_WORDS + 1);
    }
}
