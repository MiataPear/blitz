# Bolt agent panel: short design

Status: approved. Plan: `docs/superpowers/plans/2026-12-29-agent-panel.md`.

## Why

Blitz should let you give one task to several agents, watch who is doing what, and step in at any
time. The demo comes first and real agents come later. This piece is the side panel. The sample
expenses page and the agents' cursors on the page were built next, following the original mockup.

## What you see

```
+--------------------------------------+
| Bolt                      Pause   x  |
|                                      |
|        +---------------------------+ |
|        | Check the Q4 receipts...  | |
|        +---------------------------+ |
|  ▲ Verifier   Checking the total     |   solid white cursor
|  △ Exporter   Closing the export     |   outlined cursor
|  +--------------------------------+  |
|  | Steps                   3 of 4 |  |
|  | ✓ Matched 12 receipts          |  |
|  | ⚑ Flagged United Airlines      |  |
|  | ✓ Exported the summary         |  |
|  | ◌ Preparing to submit          |  |
|  +--------------------------------+  |
|  | Q4_Expenses_Draft.csv     open |  |
|  +--------------------------------+  |
|                          (butterfly) |
|  / shared tab \  +                   |
| +----------------------------------+ |
| | [Travel policy.pdf x]            | |
| | (clip)  Steer Bolt       (mic)(^)| |
| +----------------------------------+ |
+--------------------------------------+
```

### Bolt's voice

"Blitz AI" becomes "Bolt" everywhere people see or hear it: panel, tooltips, menus, notices and
screen reader labels. The toolbar keeps its sparkle icon and the panel keeps the butterfly.

| Moment | Heading | Text |
| --- | --- | --- |
| Not connected | Meet Bolt, your browsing companion | Bolt needs a model before it can help. Until then, nothing you type here is sent. |
| Ready, before your first task | Meet Bolt, your browsing companion | Hand over a task and Bolt's agents work in the tabs you pick. Watch, steer or stop them at any time. |
| Ready, after that | What should Bolt take care of? | (none) |
| Tab list | Which tabs can Bolt use? | (none) |
| Message box | Give Bolt a task / Steer Bolt | (none) |

The agents are called Verifier and Exporter.

### Five states

| State | Panel | Butterfly |
| --- | --- | --- |
| Not connected | "Meet Bolt" introduction; chat bar dimmed | Breathes slowly |
| Ready | Bolt's heading above today's tab list, which stays visible | Gentle flap, faint shimmer |
| Working | Agents, steps and files; Pause in the header | Small, perched on the chat bar, beating, characters rippling |
| Needs your OK | Card with Submit and Not yet | White, wings held open |
| Paused | Resume in the header; agents and steps say Paused | Wings folded, still |

- Submit finishes the task. Not yet pauses it. Nothing is submitted without a click on Submit.
- A message sent mid-task appears in the conversation and the agents acknowledge it. Demo agents do
  not change course.
- Pause replaces "Clear chat" while a task is active. "Clear chat" returns when it ends.
- When the task finishes, the steps stay, a one-line result appears, and the butterfly goes back to
  its Ready motion, still perched.
- Long tasks scroll. The approval card stays visible above the chat bar.
- The panel stays monochrome. White marks what needs you.

### Chat bar

From left to right: attach, message, mic, send.

**Voice.** Clicking the mic stretches it left into a white pill over almost the whole bar. Send
stays put and becomes Done.

```
idle       | (clip)  Give Bolt a task           (mic) (^) |
listening  | ( x   ..+*#@#*+..+*##*+..+*@@*+..    0:04 ) (v) |
```

- The waveform is made of the butterfly's characters and follows the real microphone. The butterfly
  beats with it too.
- Done puts editable text in the message box and never sends it. Cancel or Esc discards the
  recording. Text already typed is kept either way; new words are added after it.
- The microphone is open only while the pill is. Audio stays in memory and is dropped at the end.
- Speech becomes text on this PC. Nothing is uploaded.
- If there is no microphone or access is refused, the pill closes and a line above the bar says so.

**Attachments.** The system file picker opens and each file becomes a removable chip above the
message. The bar grows; extra chips wrap to a second row, then scroll. Shared tabs keep their tab
shape above the bar.

### Motion and access

- Reduce motion: the butterfly is still, the pill appears without stretching, and the waveform
  becomes a simple level meter.
- Animation stops when the window loses focus. The recording itself continues, with its timer.
- Every control works by keyboard and has a screen reader label. State changes are announced.

## What is real in the demo

| Part | Demo mode | Normal launch |
| --- | --- | --- |
| Agents, steps, approval | Scripted expenses task | Not connected |
| Microphone and waveform | Real | Mic dimmed |
| Speech to text | Real, on this PC, English first | Mic dimmed, because Bolt can't act on it yet |
| Attaching files | Real picker and chips; contents are not read | Dimmed |
| Opening the CSV | Says it is a sample | Not available |

## Speech model

You asked for Rust-compatible with the least RAM. **Pick: `tinyasr`, English pack.**

| Option | RAM in use | Model size | Rust | License |
| --- | --- | --- | --- | --- |
| **tinyasr** | about 46 MB (its authors' figure) | 32 MB | Pure Rust, no dependencies | GPL-3.0 |
| whisper.cpp tiny | about 273 MB (its authors' figure) | 75 MB | Bindings to C++ | MIT |
| Vosk small | about 300 MB (its authors' figure) | 40 MB | Bindings to C++ | Apache-2.0 |
| Moonshine tiny | 370 MB (one independent test) | not checked | Bindings to C++ | MIT |

- It adds punctuation and capitals itself and gives text while you speak.
- It loads when you first press the mic and unloads after a minute unused, so it costs no RAM
  otherwise.
- The English pack ships with Blitz, adding about 32 MB to the download. Other languages are
  separate packs of similar size.
- It is new: the project started in November 2026. All voice code sits in its own crate,
  `blitz-voice`, behind a small interface, so another model can replace it.
- **License:** Blitz is declared MPL-2.0. Any build we hand out with `tinyasr` inside must also
  follow GPL-3.0, so its full source must be available. `blitz-voice` is therefore an optional
  build feature, and Blitz without it stays MPL-only.
- First build step: measure real RAM and accuracy on Windows. If it uses over 100 MB or is too
  inaccurate, stop and compare again before building further on it.

## Approaches

1. **Extend the current panel (recommended).** Tasks become a new kind of entry in today's
   conversation. Keeps tab sharing, keyboard and screen reader support. Cost: the panel's layout
   code, already large, needs splitting up.
2. **A separate agent panel.** Leaves chat untouched, but means two AI panels to maintain and to
   choose between.

## How it fits the code

- **Task state** lives in a new `blitz-ui/src/agent.rs`: agents, steps, files, approval, status.
  It changes only through `AgentEvent`s, such as "step finished" or "approval needed".
- **The script** lives in `blitz-app` and plays timed `AgentEvent`s. Real agents later send the same
  events, so the panel does not change.
- **User actions** (pause, resume, approve, decline, steer, attach, start or stop the mic) leave
  the UI as new `UiCommand`s.
- **The butterfly** reuses the start page's wing-fold. The character ripple redraws at about 12
  frames a second and only while visible.
- **New libraries:** `cpal` for the microphone, `rfd` for the file picker and `tinyasr` for speech.
  Versions and Linux build packages are to be confirmed while planning.

## Checks

- Tests for each state change, including: pause during approval, steering while paused, cancelling
  voice with text already typed, and removing an attachment.
- Speech is tested against a short recorded clip, and the model is confirmed to unload when idle.
- A screenshot scene for each of the five states, plus listening and attachments.
- Existing interaction tests keep passing.

## Not in this piece

Sample expenses page, on-page cursors, real agents, a model connection for Bolt, reading
attached files, and showing real web pages.

## Decided

- Demo first, then real agents.
- Bolt replaces Blitz AI; agents are Verifier and Exporter.
- Microphone, file picker and on-device speech libraries are approved in principle.
- Proposed and not objected to: tab list stays visible; ASCII waveform.
- GPL-3.0 is fine for builds that include voice.
