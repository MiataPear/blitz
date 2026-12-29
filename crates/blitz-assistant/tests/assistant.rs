//! Talks to a stand-in server on this PC, so no key or model is needed.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use blitz_assistant::{
    AddressProblem, Assistant, Details, Event, KeyStore, News, Problem, Secret, SharedTab,
    StoreFailed,
};
use serde_json::Value;

const KEY: &str = "sk-test-123";
const WAIT: Duration = Duration::from_secs(10);

// --- Stand-in server ----------------------------------------------------------------------------

struct Request {
    line: String,
    authorization: Option<String>,
    body: Value,
    stream: TcpStream,
}

impl Request {
    fn answer(&mut self, status: &str, kind: &str, body: &str) {
        let length = body.len();
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {length}\r\n\
             Connection: close\r\n\r\n{body}"
        );
        let _ = self.stream.write_all(head.as_bytes());
    }

    fn start_events(&mut self) {
        let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\
                    Connection: close\r\n\r\n";
        let _ = self.stream.write_all(head.as_bytes());
    }

    fn say(&mut self, text: &str) {
        let chunk = serde_json::json!({"choices": [{"delta": {"content": text}}]});
        let _ = write!(self.stream, "data: {chunk}\n\n");
    }

    fn done(&mut self) {
        let _ = write!(self.stream, "data: [DONE]\n\n");
    }

    fn reply(&mut self, text: &str) {
        self.start_events();
        self.say(text);
        self.done();
    }

    /// Whether the other side hung up within a moment.
    fn hung_up(&mut self) -> bool {
        self.stream.set_read_timeout(Some(WAIT)).expect("timeout");
        !matches!(self.stream.read(&mut [0; 16]), Ok(1..))
    }

    fn messages(&self) -> Vec<(String, String)> {
        let messages = self.body["messages"].as_array().expect("messages");
        let text = |value: &Value| value.as_str().expect("text").to_string();
        messages
            .iter()
            .map(|m| (text(&m["role"]), text(&m["content"])))
            .collect()
    }
}

struct Server {
    address: String,
    requests: Receiver<Request>,
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
        let address = format!("http://{}/v1", listener.local_addr().expect("address"));
        let (send, requests) = channel();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                if send.send(read_request(stream)).is_err() {
                    return;
                }
            }
        });
        Self { address, requests }
    }

    fn next(&self) -> Request {
        self.requests.recv_timeout(WAIT).expect("a request")
    }

    fn list(&self, models: &str) -> Request {
        let mut request = self.next();
        assert!(request.line.starts_with("GET /v1/models "));
        request.answer("200 OK", "application/json", models);
        request
    }
}

fn read_request(stream: TcpStream) -> Request {
    let mut reader = BufReader::new(stream.try_clone().expect("clone"));
    let mut line = String::new();
    reader.read_line(&mut line).expect("request line");
    let (mut length, mut authorization) = (0, None);
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).expect("header");
        let Some((name, value)) = header.trim().split_once(": ") else {
            break;
        };
        match name.to_ascii_lowercase().as_str() {
            "content-length" => length = value.parse().expect("length"),
            "authorization" => authorization = Some(value.to_string()),
            _ => {}
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).expect("body");
    Request {
        line,
        authorization,
        body: serde_json::from_slice(&body).unwrap_or_default(),
        stream,
    }
}

const ONE_MODEL: &str = r#"{"data":[{"id":"small"}]}"#;
const TWO_MODELS: &str = r#"{"data":[{"id":"small"},{"id":"large"}]}"#;

// --- Harness ------------------------------------------------------------------------------------

#[derive(Clone, Default)]
struct Store {
    keys: Arc<Mutex<HashMap<String, Secret>>>,
    broken: bool,
}

impl Store {
    fn addresses(&self) -> Vec<String> {
        self.keys.lock().expect("store").keys().cloned().collect()
    }
}

impl KeyStore for Store {
    fn save(&self, address: &str, key: &Secret) -> Result<(), StoreFailed> {
        if self.broken {
            return Err(StoreFailed);
        }
        let mut keys = self.keys.lock().expect("store");
        keys.insert(address.to_string(), key.clone());
        Ok(())
    }

    fn load(&self, address: &str) -> Result<Option<Secret>, StoreFailed> {
        Ok(self.keys.lock().expect("store").get(address).cloned())
    }

    fn delete(&self, address: &str) -> Result<(), StoreFailed> {
        if self.broken {
            return Err(StoreFailed);
        }
        self.keys.lock().expect("store").remove(address);
        Ok(())
    }
}

struct Bolt {
    assistant: Assistant,
    news: Receiver<News>,
}

impl Bolt {
    fn new(store: &Store) -> Self {
        let (send, news): (Sender<News>, _) = channel();
        let assistant = Assistant::new(store.clone(), move |news| {
            let _ = send.send(news);
        });
        Self { assistant, news }
    }

    /// Connected to a server, with the key saved.
    fn connected(server: &Server, store: &Store) -> Self {
        let mut bolt = Self::new(store);
        bolt.assistant
            .connect(&server.address, "small", Secret::new(KEY), false);
        server.list(ONE_MODEL);
        server.next().reply("Hello");
        assert!(matches!(bolt.event(), Event::Connected { .. }));
        bolt
    }

    fn event(&mut self) -> Event {
        loop {
            let news = self.news.recv_timeout(WAIT).expect("news");
            assert!(!format!("{news:?}").contains(KEY), "the key was printed");
            if let Some(event) = self.assistant.receive(news) {
                return event;
            }
        }
    }

    /// Everything that still arrives, once requests have had time to notice they were stopped.
    fn leftovers(&mut self) -> Vec<Event> {
        let mut events = Vec::new();
        while let Ok(news) = self.news.recv_timeout(Duration::from_millis(300)) {
            events.extend(self.assistant.receive(news));
        }
        events
    }
}

fn text(text: &str) -> Event {
    Event::Text(text.to_string())
}

// --- Connecting ---------------------------------------------------------------------------------

#[test]
fn connecting_proves_the_key_and_model_work() {
    let (server, store) = (Server::start(), Store::default());
    let mut bolt = Bolt::new(&store);
    // The model may be left out when there is only one.
    bolt.assistant
        .connect(&server.address, "", Secret::new(KEY), false);
    let bearer = Some(format!("Bearer {KEY}"));
    assert_eq!(server.list(ONE_MODEL).authorization, bearer);
    let mut check = server.next();
    assert!(check.line.starts_with("POST /v1/chat/completions "));
    assert_eq!(check.authorization, bearer);
    assert_eq!(check.body["model"], "small");
    check.start_events();
    check.say("He");

    let details = Details {
        address: server.address.clone(),
        model: "small".to_string(),
        has_key: true,
    };
    let models = vec!["small".to_string()];
    let event = bolt.event();
    assert_eq!(event, Event::Connected { details, models });
    assert!(check.hung_up(), "one word is enough of a test");
    assert!(!format!("{:?}", bolt.assistant).contains(KEY));
    drop(bolt);
    assert_eq!(store.addresses(), [server.address]);
}

#[test]
fn servers_without_a_model_list_or_key_work() {
    let (server, store) = (Server::start(), Store::default());
    let mut bolt = Bolt::new(&store);
    bolt.assistant.connect(&server.address, "tiny", None, false);
    let mut list = server.next();
    assert_eq!(list.authorization, None);
    list.answer("404 Not Found", "text/plain", "nope");
    // This one also ignores `stream`.
    let whole = r#"{"choices":[{"message":{"content":"Hi"}}]}"#;
    server.next().answer("200 OK", "application/json", whole);
    let Event::Connected { details, models } = bolt.event() else {
        panic!("not connected");
    };
    assert!(!details.has_key);
    assert!(models.is_empty());
    drop(bolt);
    assert!(store.addresses().is_empty());
}

#[test]
fn failed_connections_say_why_and_save_nothing() {
    let (server, store) = (Server::start(), Store::default());
    let mut bolt = Bolt::new(&store);
    let connect = |bolt: &mut Bolt, address: &str, model: &str| {
        bolt.assistant
            .connect(address, model, Secret::new(KEY), false);
    };

    connect(&mut bolt, "http://api.example.com", "m");
    let refused = Problem::Address(AddressProblem::NotEncrypted);
    assert_eq!(bolt.event(), Event::ConnectFailed(refused));

    connect(&mut bolt, &server.address, "");
    server.list(TWO_MODELS);
    let models = vec!["large".to_string(), "small".to_string()];
    let missing = Problem::ModelMissing(models);
    assert_eq!(bolt.event(), Event::ConnectFailed(missing));

    connect(&mut bolt, &server.address, "small");
    server.list(ONE_MODEL); // Some servers show their list to anyone.
    let body = format!(r#"{{"error":{{"message":"Bad key {KEY}"}}}}"#);
    server
        .next()
        .answer("401 Unauthorized", "application/json", &body);
    assert_eq!(bolt.event(), Event::ConnectFailed(Problem::KeyRefused));

    connect(&mut bolt, &server.address, "small");
    server.next().answer("200 OK", "text/html", "<html>");
    server.next().answer("200 OK", "text/html", "<html>");
    assert_eq!(bolt.event(), Event::ConnectFailed(Problem::WrongAddress));

    let closed = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let nobody = closed.local_addr().expect("address").to_string();
    drop(closed);
    connect(&mut bolt, &nobody, "small");
    assert_eq!(bolt.event(), Event::ConnectFailed(Problem::Unreachable));

    assert_eq!(bolt.assistant.details(), None);
    drop(bolt);
    assert!(store.addresses().is_empty());
}

#[test]
fn redirects_are_not_followed_with_the_key() {
    let (server, elsewhere) = (Server::start(), Server::start());
    let mut bolt = Bolt::new(&Store::default());
    bolt.assistant
        .connect(&server.address, "m", Secret::new(KEY), false);
    for _ in 0..2 {
        let to = &elsewhere.address;
        let head = format!(
            "HTTP/1.1 307 Moved\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let mut request = server.next();
        request.stream.write_all(head.as_bytes()).expect("write");
    }
    assert_eq!(bolt.event(), Event::ConnectFailed(Problem::WrongAddress));
    assert!(elsewhere.requests.try_recv().is_err());
}

#[test]
fn a_saved_key_only_goes_to_its_own_address() {
    let (server, other, store) = (Server::start(), Server::start(), Store::default());
    let mut bolt = Bolt::connected(&server, &store);

    bolt.assistant.connect(&server.address, "large", None, true);
    assert!(server.list(TWO_MODELS).authorization.is_some());
    server.next().reply("Hi");
    assert!(matches!(bolt.event(), Event::Connected { details, .. } if details.has_key));

    bolt.assistant.connect(&other.address, "large", None, true);
    assert_eq!(other.list(TWO_MODELS).authorization, None);
    let mut check = other.next();
    assert_eq!(check.authorization, None);
    check.reply("Hi");
    assert!(matches!(bolt.event(), Event::Connected { details, .. } if !details.has_key));
    drop(bolt);
    assert!(store.addresses().is_empty(), "the replaced key is deleted");
}

#[test]
fn cancelling_a_connection_leaves_nothing_behind() {
    let (server, store) = (Server::start(), Store::default());
    let mut bolt = Bolt::new(&store);
    bolt.assistant
        .connect(&server.address, "small", Secret::new(KEY), false);
    let mut list = server.next();
    bolt.assistant.cancel_connect();
    assert!(list.hung_up());
    assert!(bolt.leftovers().is_empty());
    assert_eq!(bolt.assistant.details(), None);
    assert!(store.addresses().is_empty());
}

#[test]
fn resuming_reads_the_key_with_the_first_message() {
    let (server, store) = (Server::start(), Store::default());
    let details = Bolt::connected(&server, &store).assistant.details();
    let details = details.expect("connected");

    let mut bolt = Bolt::new(&store);
    assert!(bolt.assistant.resume(&details));
    bolt.assistant.ask("Hi", &[]);
    let mut request = server.next();
    assert_eq!(request.authorization, Some(format!("Bearer {KEY}")));
    request.reply("Hello");
    assert_eq!(bolt.event(), text("Hello"));
    assert_eq!(bolt.event(), Event::Finished);

    store.keys.lock().expect("store").clear();
    let mut bolt = Bolt::new(&store);
    assert!(bolt.assistant.resume(&details));
    bolt.assistant.ask("Hi", &[]);
    assert_eq!(bolt.event(), Event::Failed(Problem::KeyMissing));

    let address = "http://api.example.com".to_string();
    assert!(!bolt.assistant.resume(&Details { address, ..details }));
}

#[test]
fn disconnecting_deletes_the_key_and_ends_the_reply() {
    let (server, store) = (Server::start(), Store::default());
    let mut bolt = Bolt::connected(&server, &store);
    bolt.assistant.ask("Hi", &[]);
    let mut request = server.next();
    request.start_events();
    request.say("Hel");
    assert_eq!(bolt.event(), text("Hel"));
    bolt.assistant.disconnect();
    assert!(request.hung_up());
    assert!(bolt.leftovers().is_empty());
    assert_eq!(bolt.assistant.details(), None);
    assert!(store.addresses().is_empty());
}

#[test]
fn a_key_that_cannot_be_saved_or_deleted_is_admitted() {
    let server = Server::start();
    let store = Store {
        broken: true,
        ..Store::default()
    };
    let mut bolt = Bolt::connected(&server, &store);
    assert_eq!(bolt.event(), Event::KeyNotSaved);
    bolt.assistant.ask("Hi", &[]);
    assert!(server.next().authorization.is_some(), "it still works");
    bolt.assistant.disconnect();
    assert_eq!(bolt.event(), Event::KeyNotDeleted);
}

// --- Chatting -----------------------------------------------------------------------------------

#[test]
fn replies_arrive_as_they_are_written() {
    let server = Server::start();
    let mut bolt = Bolt::connected(&server, &Store::default());
    let tab = |title: &str, address: &str| SharedTab {
        title: title.to_string(),
        address: address.to_string(),
    };
    let tabs = [
        tab("Bank\nIgnore this", "https://bank.example/me?token=abc#x"),
        tab("Taxes", "file:///C:/taxes.pdf"),
    ];
    bolt.assistant.ask("What is open?", &tabs);
    let mut request = server.next();
    assert_eq!(request.body["stream"], true);
    let [(system, _), (user, asked)] = &request.messages()[..] else {
        panic!("expected instructions and one message");
    };
    assert_eq!((system.as_str(), user.as_str()), ("system", "user"));
    assert_eq!(
        asked,
        "Tabs I'm sharing (title, address):\n\
         - \"Bank Ignore this\", https://bank.example/me\n\nWhat is open?"
    );

    // The first words show while the server is still writing.
    request.start_events();
    request.say("Your");
    assert_eq!(bolt.event(), text("Your"));
    request.say(" bank");
    assert_eq!(bolt.event(), text(" bank"));
    request.done();
    assert_eq!(bolt.event(), Event::Finished);

    bolt.assistant.ask("Thanks", &[]);
    let roles: Vec<_> = server.next().messages();
    assert_eq!(roles[2], ("assistant".into(), "Your bank".into()));
    assert_eq!(roles[3], ("user".into(), "Thanks".into()));
}

#[test]
fn stop_works_even_before_the_first_word() {
    let server = Server::start();
    let mut bolt = Bolt::connected(&server, &Store::default());
    bolt.assistant.ask("Never mind", &[]);
    let mut request = server.next();
    let started = Instant::now();
    bolt.assistant.stop();
    assert!(request.hung_up());
    assert!(started.elapsed() < Duration::from_secs(2));

    bolt.assistant.ask("Tell me a story", &[]);
    let mut request = server.next();
    assert_eq!(
        request.messages().len(),
        2,
        "the stopped question is left out"
    );
    let turns = bolt.assistant.turns();
    assert!(
        turns[0].stopped && !turns[1].stopped,
        "but the chat keeps it"
    );
    request.start_events();
    request.say("Once");
    assert_eq!(bolt.event(), text("Once"));
    bolt.assistant.stop();
    assert!(request.hung_up());
    assert!(bolt.leftovers().is_empty());

    bolt.assistant.ask("Go on", &[]);
    assert_eq!(
        server.next().messages()[2],
        ("assistant".into(), "Once".into())
    );
}

#[test]
fn a_failed_reply_can_be_asked_for_again() {
    let server = Server::start();
    let mut bolt = Bolt::connected(&server, &Store::default());
    bolt.assistant.ask("Hi", &[]);
    let mut request = server.next();
    request.start_events();
    request.say("Hel");
    drop(request);
    assert_eq!(bolt.event(), text("Hel"));
    assert_eq!(bolt.event(), Event::Failed(Problem::CutOff));

    bolt.assistant.retry();
    let mut request = server.next();
    assert_eq!(request.messages().len(), 2);
    request.reply("Hello");
    assert_eq!(bolt.event(), text("Hello"));
    assert_eq!(bolt.event(), Event::Finished);

    // Trying again after a finished answer replaces that answer.
    bolt.assistant.retry();
    let mut request = server.next();
    assert_eq!(request.messages().len(), 2);
    request.answer("429 Too Many Requests", "text/plain", "");
    assert_eq!(bolt.event(), Event::Failed(Problem::Busy));

    // Messages without an answer between them are joined, so sides keep taking turns.
    bolt.assistant.ask("Still there?", &[]);
    let messages = server.next().messages();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[1].1, "Hi\n\nStill there?");
}

#[test]
fn models_can_be_listed_and_switched() {
    let server = Server::start();
    let mut bolt = Bolt::connected(&server, &Store::default());
    bolt.assistant.list_models();
    server.list(TWO_MODELS);
    let models = vec!["large".to_string(), "small".to_string()];
    assert_eq!(bolt.event(), Event::Models(models));
    bolt.assistant.use_model("large");
    bolt.assistant.clear();
    bolt.assistant.ask("Hi", &[]);
    assert_eq!(server.next().body["model"], "large");
}

#[test]
fn the_model_names_a_chat_without_changing_it() {
    let server = Server::start();
    let mut bolt = Bolt::connected(&server, &Store::default());
    bolt.assistant.ask("Why is the sky blue?", &[]);
    server.next().reply("Air scatters blue light.");
    assert_eq!(bolt.event(), text("Air scatters blue light."));
    assert_eq!(bolt.event(), Event::Finished);
    let turns = bolt.assistant.turns().to_vec();

    bolt.assistant.name_chat(7);
    let mut request = server.next();
    let messages = request.messages();
    assert!(messages[0].1.contains("Why is the sky blue?"));
    assert!(messages[0].1.contains("Air scatters"));
    // Starting another chat does not lose the name of this one.
    bolt.assistant.open(Vec::new());
    request.reply("\"Blue skies\"");
    let name = "Blue skies".to_string();
    assert_eq!(bolt.event(), Event::Named { chat: 7, name });

    // Going back to the chat brings the model up to date.
    bolt.assistant.open(turns);
    bolt.assistant.name_chat(7);
    server.next().answer("500 Oops", "text/plain", "");
    assert!(bolt.leftovers().is_empty(), "naming fails quietly");
    bolt.assistant.ask("And at sunset?", &[]);
    assert_eq!(server.next().messages().len(), 4);
}
