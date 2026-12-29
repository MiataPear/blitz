# Bolt Agent Panel Implementation Plan

> Executed inline in one session (the user approved the design and said to start). Steps use
> checkboxes. No commits unless the user asks.

**Goal:** Turn the Blitz AI panel into Bolt: a scripted two-agent task with steps, files, approval,
pause and steering, an animated butterfly, attachments, and on-device voice input.

**Architecture:** `blitz-ui` holds task state changed only by `AgentEvent`s and emits
`UiCommand`s. `blitz-app` plays a timed demo script and owns the file picker and microphone.
`blitz-voice` wraps `cpal` and `tinyasr` behind a small interface, as an optional feature.

**Tech stack:** Rust 1.92, FemtoVG, winit, AccessKit; new: `cpal` 0.18, `rfd` 0.18,
`tinyasr` =0.1.0, `flate2` 1.

**Spec:** `docs/superpowers/specs/2026-12-29-agent-panel-design.md`

## Global constraints

- Monochrome only; white marks what needs the user. Agent names: Verifier, Exporter.
- "Blitz AI" appears nowhere people see or hear it.
- Nothing is submitted without a click on Submit. Voice text is never sent by itself.
- Microphone open only while the pill is; audio in memory only.
- A normal launch stays "not connected": mic and attach disabled.
- Builds without `voice` contain no GPL code. Default features stay as they are.
- `cargo fmt --check` and `clippy -D warnings` pass with default features and `capture,voice`.

## Measured first (Windows, 11.4 s clip of a synthetic voice)

54 MB with the model loaded, 60 MB highest in use, 94 MB for a moment while loading, 7-9 MB after
unloading. Every word right except that "four hundred dollars" became "400". A finished recording
takes 0.5 s; live decoding took 5 s of CPU, so Blitz transcribes on Done. Under the 100 MB limit.

## Review focus

1. Cancel, then record again at once: the first recording's text must not appear in the second.
2. Panel closed mid-recording or mid-task: mic closes, task pauses rather than running unseen.
3. Nothing said, or silence: a line says so; typed text is untouched.
4. Many steps, or a small window: conversation scrolls and the approval card stays visible.
5. The same file picked twice, very long names, or many files: one chip each, shortened, scrolling.

## Files

| File | Responsibility |
| --- | --- |
| `blitz-ui/src/agent.rs` (new) | `Task`, `AgentEvent`, `AgentCommand`, status rules |
| `blitz-ui/src/voice.rs` (new) | `VoiceInput` state, `VoiceCommand`, `Attachment` |
| `blitz-ui/src/butterfly.rs` (new) | Mood to pose: fold, ripple, shimmer, colour |
| `blitz-ui/src/scene/ai.rs` (new) | Panel layout, moved out of `scene.rs` and split up |
| `blitz-ui/src/paint/{ai,bolt,composer}.rs` | Panel, task and butterfly, chat bar |
| `blitz-app/src/demo.rs` (new) | Timed script |
| `blitz-app/src/picker.rs` (new) | System file picker |
| `blitz-voice/` (new) | Microphone, resampling, speech, idle unload |

## Tasks

### 1. Rename to Bolt
- [ ] Test: no region label, tooltip or notice contains "Blitz AI".
- [ ] Rename copy as in the spec's table.

### 2. Task state (`agent.rs`)
- Produces: `Task::apply(AgentEvent)`, `Task::status() -> TaskStatus {Working, NeedsApproval,
  Paused, Finished}`, `Ui::agent_event(AgentEvent)`, `UiCommand::Agent(AgentCommand)` with
  `Start, Steer, Pause, Resume, Approve, Decline, Stop, OpenFile`.
- [ ] Tests: pause during approval keeps the approval and resume restores it; Not yet pauses;
  Submit emits `Approve` once; steering while paused adds a message and stays paused; closing the
  panel pauses; Clear chat returns only when the task ends.
- [ ] Implement; `UiModel::agents_ready` separates tasks from today's "no model" reply.

### 3. Layout, painting and scrolling
- [ ] Move `place_ai` to `scene/ai.rs`; existing tests still pass.
- [ ] Tests: approval card stays above the chat bar at 820x600; long tasks scroll by wheel and
  Page Up/Down and stick to the bottom otherwise.
- [ ] Task view, approval card, header buttons, live announcements.

### 4. Butterfly
- [ ] Tests: approval and paused poses are still; working ripples; reduced motion never asks for
  frames; losing focus stops frames.
- [ ] Draw per character; 12 frames a second.

### 5. Attachments and voice pill
- Produces: `Ui::attach(Vec<PathBuf>)`, `Ui::voice_level(f32)`, `Ui::voice_text(&str)`,
  `Ui::voice_failed(&str)`, `Ui::voice_transcribing()`, `UiCommand::{PickFiles, Voice(VoiceCommand)}`.
- [ ] Tests: Done appends to typed text and does not send; Cancel and Esc keep typed text; failure
  closes the pill with a line; duplicates ignored; removing a chip; disabled when not connected.

### 6. `blitz-voice`, demo script, app wiring
- Produces: `Recorder::new(on_event)`, `start() -> u64`, `finish()`, `cancel()`; events carry the
  session number.
- [ ] Tests: resampler keeps 1 kHz and removes 10 kHz; stale sessions are ignored; script order,
  pause and approval; speech against a clip (`BLITZ_VOICE_CLIP`), and idle unload.
- [ ] CI and Dockerfile get `libasound2-dev`, which `cpal` needs on Linux.

### 7. Checks
- [ ] fmt, clippy and tests for default and `capture,voice` builds; capture every scene and look at
  each; update `docs/ui.md`.
