//! Requests to the endpoint. Everything here blocks, so it runs on threads of its own.

use std::io::{BufRead, BufReader, Read};
use std::time::Duration;

use serde_json::{Value, json};
use ureq::http::Response;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::{Agent, Body};

use crate::ToolCall;
use crate::endpoint::Endpoint;
use crate::key::Secret;
use crate::problem::{Problem, refuses_tools};
use crate::stream::{first_event, read_events, read_whole};

const CONNECT: Duration = Duration::from_secs(15);
/// Local servers can need minutes to load a model before the first word.
const QUIET: Duration = Duration::from_secs(300);
/// Listing models is a convenience, so it gives up sooner.
const LISTING: Duration = Duration::from_secs(20);
const MAX_ERROR: u64 = 64 * 1024;
const MAX_ANSWER: u64 = 8 * 1024 * 1024;
const BUFFER: usize = 16 * 1024;

/// Where to send requests, and as whom.
#[derive(Debug, Clone)]
pub(crate) struct Connection {
    pub endpoint: Endpoint,
    pub model: String,
    pub key: Option<Secret>,
}

/// What to ask a model.
pub(crate) struct Prompt {
    pub messages: Vec<Value>,
    pub tools: Vec<Value>,
    /// What to send instead of `messages` if the server turns out not to take tools.
    pub without_tools: Option<Vec<Value>>,
}

/// Why a request got no reply.
struct Failed {
    problem: Problem,
    /// The server may have refused it because of the tools.
    refused_tools: bool,
}

impl From<Problem> for Failed {
    fn from(problem: Problem) -> Self {
        Self {
            problem,
            refused_tools: false,
        }
    }
}

/// How a server chose to answer.
enum Answer {
    Whole(String),
    Events(Box<dyn BufRead>),
}

/// A web client for one request. Shutting it down ends that request at once.
pub(crate) fn agent(endpoint: &Endpoint) -> Agent {
    let tls = TlsConfig::builder()
        .provider(TlsProvider::NativeTls)
        .root_certs(RootCerts::PlatformVerifier)
        .build();
    let mut config = Agent::config_builder()
        .tls_config(tls)
        .http_status_as_error(false)
        // The key must only go to the address people typed.
        .max_redirects(0)
        .timeout_resolve(Some(CONNECT))
        .timeout_connect(Some(CONNECT))
        .timeout_per_read(Some(QUIET))
        .timeout_per_write(Some(QUIET))
        .input_buffer_size(BUFFER)
        .output_buffer_size(BUFFER)
        .user_agent("Blitz");
    if endpoint.is_private() {
        config = config.proxy(None);
    }
    config.build().new_agent()
}

impl Connection {
    fn key(&self) -> Option<&str> {
        self.key.as_ref().map(Secret::expose)
    }

    /// The `Authorization` header, if there is a key.
    fn authorization(&self) -> Result<Option<String>, Problem> {
        match &self.key {
            Some(key) if !key.is_sendable() => Err(Problem::KeyRefused),
            key => Ok(key.as_ref().map(|key| format!("Bearer {}", key.expose()))),
        }
    }

    /// Names of the models the server offers.
    pub fn list_models(&self, agent: &Agent) -> Result<Vec<String>, Problem> {
        let mut request = agent
            .get(self.endpoint.url("models"))
            .config()
            .timeout_global(Some(LISTING))
            .build();
        if let Some(authorization) = self.authorization()? {
            request = request.header("Authorization", authorization);
        }
        let answer = request.call().map_err(|e| Problem::from_transport(&e))?;
        let body = self.success(answer).map_err(|failed| failed.problem)?.0;
        let body = read_text(body, MAX_ANSWER)?;
        let value: Value = serde_json::from_str(&body).map_err(|_| Problem::WrongAddress)?;
        let models = value["data"].as_array().ok_or(Problem::WrongAddress)?;
        let mut names: Vec<String> = models
            .iter()
            .filter_map(|model| model["id"].as_str())
            .map(str::to_string)
            .collect();
        names.sort_unstable();
        names.dedup();
        Ok(names)
    }

    /// Ask for a reply, passing on its text as it arrives. Returns the tools it calls.
    ///
    /// A server that refuses the tools is asked once more without them. If it takes that,
    /// `on_no_tools` is told before any of the reply.
    pub fn reply(
        &self,
        agent: &Agent,
        prompt: &Prompt,
        on_text: &mut dyn FnMut(&str),
        on_no_tools: &mut dyn FnMut(),
    ) -> Result<Vec<ToolCall>, Problem> {
        let mut tools = !prompt.tools.is_empty();
        let answer = match self.ask(agent, &prompt.messages, &prompt.tools) {
            Err(failed) if failed.refused_tools && tools => {
                let messages = prompt.without_tools.as_ref().unwrap_or(&prompt.messages);
                let answer = self.ask(agent, messages, &[]);
                let answer = answer.map_err(|failed| failed.problem)?;
                tools = false;
                on_no_tools();
                answer
            }
            answer => answer.map_err(|failed| failed.problem)?,
        };
        match answer {
            Answer::Whole(body) => read_whole(&body, self.key(), tools, on_text),
            Answer::Events(events) => read_events(events, self.key(), tools, on_text),
        }
    }

    /// Send a short message to prove the address, key, and model work together. Stops at the first
    /// sign of a reply.
    pub fn check(&self, agent: &Agent) -> Result<(), Problem> {
        let hello = [json!({"role": "user", "content": "Hi"})];
        let answer = self.ask(agent, &hello, &[]);
        match answer.map_err(|failed| failed.problem)? {
            Answer::Whole(body) => match read_whole(&body, self.key(), false, &mut |_| {}) {
                Ok(_) | Err(Problem::Empty) => Ok(()),
                Err(problem) => Err(problem),
            },
            Answer::Events(events) => first_event(events, self.key()),
        }
    }

    fn ask(&self, agent: &Agent, messages: &[Value], tools: &[Value]) -> Result<Answer, Failed> {
        let mut request = json!({"model": self.model, "messages": messages, "stream": true});
        if !tools.is_empty() {
            request["tools"] = json!(tools);
        }
        let mut post = agent
            .post(self.endpoint.url("chat/completions"))
            .header("Content-Type", "application/json");
        if let Some(authorization) = self.authorization()? {
            post = post.header("Authorization", authorization);
        }
        let answer = post
            .send(request.to_string())
            .map_err(|e| Problem::from_transport(&e))?;
        let (body, kind) = self.success(answer)?;
        if kind.contains("application/json") {
            return Ok(Answer::Whole(read_text(body, MAX_ANSWER)?));
        }
        if kind.contains("text/html") {
            return Err(Problem::WrongAddress.into());
        }
        let reader = BufReader::with_capacity(BUFFER, body.into_reader());
        Ok(Answer::Events(Box::new(reader)))
    }

    /// The body and content type of a successful answer.
    fn success(&self, answer: Response<Body>) -> Result<(Body, String), Failed> {
        let status = answer.status();
        let (parts, body) = answer.into_parts();
        if !status.is_success() {
            let words = read_text(body, MAX_ERROR).unwrap_or_default();
            return Err(Failed {
                problem: Problem::from_answer(status.as_u16(), &words, self.key()),
                refused_tools: refuses_tools(status.as_u16(), &words),
            });
        }
        let kind = parts.headers.get("content-type");
        let kind = kind.and_then(|kind| kind.to_str().ok()).unwrap_or_default();
        Ok((body, kind.to_ascii_lowercase()))
    }
}

fn read_text(body: Body, limit: u64) -> Result<String, Problem> {
    let mut bytes = Vec::new();
    let read = body.into_reader().take(limit).read_to_end(&mut bytes);
    read.map_err(|_| Problem::CutOff)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}
