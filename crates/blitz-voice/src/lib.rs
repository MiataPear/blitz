//! Voice input for Blitz: records the microphone and turns speech into text on this PC.
//!
//! Audio stays in memory, only while recording, and is never sent anywhere. The speech models
//! load when recording starts and unload after a minute without use.
//!
//! Everything about the microphone and the speech library stays inside this crate, so another
//! library can replace them without touching the browser.

mod microphone;
mod resample;
mod speech;

use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::Duration;

use microphone::{Heard, Microphone};
pub use resample::resample;
pub use speech::{SAMPLE_RATE, Speech};

/// Unused models are unloaded after this long.
pub const IDLE_UNLOAD: Duration = Duration::from_secs(60);
/// A recording finishes by itself after this long.
pub const MAX_SECONDS: u32 = 120;

/// Why recording did not work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceError {
    NoMicrophone,
    NoPermission,
    Busy,
    /// The microphone was unplugged or taken away while recording.
    Interrupted,
    Failed,
}

/// What happened in a recording.
#[derive(Debug, Clone, PartialEq)]
pub enum VoiceEvent {
    /// Loudness in `0.0..=1.0`, about 20 times a second.
    Level(f32),
    /// The microphone is closed and the recording is becoming text.
    Transcribing,
    /// What was said; empty when nothing was.
    Text(String),
    Failed(VoiceError),
}

#[derive(Clone, Copy)]
enum Command {
    Start(u64),
    Finish,
    Cancel,
    Quit,
    /// The microphone failed during this recording.
    Broken(u64, VoiceError),
    /// This recording reached [`MAX_SECONDS`].
    Full(u64),
}

type OnEvent = Arc<dyn Fn(u64, VoiceEvent) + Send + Sync>;

/// Records and transcribes on its own thread.
///
/// Every event carries the number of the recording it belongs to, so anything that arrives late
/// from an earlier one can be told apart.
pub struct Recorder {
    commands: Sender<Command>,
    session: u64,
}

impl std::fmt::Debug for Recorder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Recorder")
            .field("session", &self.session)
            .finish_non_exhaustive()
    }
}

impl Recorder {
    /// `on_event` is called from other threads.
    pub fn new(on_event: impl Fn(u64, VoiceEvent) + Send + Sync + 'static) -> Self {
        let (commands, received) = channel();
        let worker = Worker {
            commands: commands.clone(),
            on_event: Arc::new(on_event),
            recording: None,
            speech: None,
        };
        thread::spawn(move || worker.run(&received));
        Self {
            commands,
            session: 0,
        }
    }

    /// Open the microphone, returning this recording's number.
    pub fn start(&mut self) -> u64 {
        self.session += 1;
        self.send(Command::Start(self.session));
        self.session
    }

    /// Close the microphone and turn the recording into text.
    pub fn finish(&self) {
        self.send(Command::Finish);
    }

    /// Close the microphone and forget the recording.
    pub fn cancel(&self) {
        self.send(Command::Cancel);
    }

    fn send(&self, command: Command) {
        // Fails only if the worker is gone, and then nothing is recording.
        let _ = self.commands.send(command);
    }
}

impl Drop for Recorder {
    /// Stop the worker, which closes the microphone.
    fn drop(&mut self) {
        self.send(Command::Quit);
    }
}

struct Worker {
    commands: Sender<Command>,
    on_event: OnEvent,
    recording: Option<(u64, Microphone)>,
    speech: Option<Speech>,
}

impl Worker {
    fn run(mut self, received: &Receiver<Command>) {
        loop {
            // Only wait with a deadline when there is something to unload.
            let command = if self.speech.is_some() && self.recording.is_none() {
                match received.recv_timeout(IDLE_UNLOAD) {
                    Ok(command) => command,
                    Err(RecvTimeoutError::Timeout) => {
                        self.speech = None;
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            } else {
                match received.recv() {
                    Ok(command) => command,
                    Err(_) => return,
                }
            };
            if matches!(command, Command::Quit) {
                return;
            }
            self.handle(command);
        }
    }

    fn handle(&mut self, command: Command) {
        let current = self.recording.as_ref().map(|(session, _)| *session);
        match command {
            Command::Start(session) => {
                self.recording = None;
                match self.open(session) {
                    Ok(microphone) => {
                        self.recording = Some((session, microphone));
                        // Already recording, so loading the models costs no speech.
                        self.load_speech(session);
                    }
                    Err(error) => (self.on_event)(session, VoiceEvent::Failed(error)),
                }
            }
            Command::Finish => self.transcribe(),
            Command::Full(session) if current == Some(session) => self.transcribe(),
            Command::Cancel => self.recording = None,
            Command::Broken(session, error) if current == Some(session) => {
                self.recording = None;
                (self.on_event)(session, VoiceEvent::Failed(error));
            }
            Command::Full(_) | Command::Broken(..) | Command::Quit => {}
        }
    }

    fn open(&self, session: u64) -> Result<Microphone, VoiceError> {
        let on_event = Arc::clone(&self.on_event);
        let commands = self.commands.clone();
        Microphone::open(MAX_SECONDS, move |heard| match heard {
            Heard::Level(level) => on_event(session, VoiceEvent::Level(level)),
            Heard::Full => {
                let _ = commands.send(Command::Full(session));
            }
            Heard::Failed(error) => {
                let _ = commands.send(Command::Broken(session, error));
            }
        })
    }

    fn load_speech(&mut self, session: u64) {
        if self.speech.is_some() {
            return;
        }
        match Speech::load() {
            Ok(speech) => self.speech = Some(speech),
            Err(error) => {
                eprintln!("blitz-voice: {error}");
                self.recording = None;
                (self.on_event)(session, VoiceEvent::Failed(VoiceError::Failed));
            }
        }
    }

    fn transcribe(&mut self) {
        let Some((session, microphone)) = self.recording.take() else {
            return;
        };
        let (audio, rate) = microphone.finish();
        (self.on_event)(session, VoiceEvent::Transcribing);
        if let Some(speech) = &self.speech {
            let text = speech.text(&resample(&audio, rate, SAMPLE_RATE));
            (self.on_event)(session, VoiceEvent::Text(text));
        }
    }
}
