# Connecting a model to Bolt: short design

Status: approved on 2026-12-29, with one change: you use your own API endpoint and key. The first
draft connected to Claude only.

## Why

Bolt's panel works, but nothing answers. This piece lets you connect a model and have a real
conversation. It is also the base that real agents will need later.

**What it can't do yet:** read or act on web pages. Blitz has no web engine that shows real pages,
so Bolt will know which tabs you shared, but not what they say. It must say so when asked.

## What you see

**1. Connect.** The "Meet Bolt" screen gets three fields.

```
|  Meet Bolt, your browsing companion  |
|  Connect Bolt to a model through any |
|  OpenAI-compatible endpoint.         |
|  +--------------------------------+  |
|  | Address  https://…/v1          |  |
|  | API key  ••••••••••            |  |
|  | Model    my-model              |  |
|  +--------------------------------+  |
|  ( Connect )                         |
```

- The key shows as dots, on screen and to screen readers, and can't be copied out of the field.
- The key may be empty, for servers that need none. The model may be empty if the server offers
  exactly one.
- Connect sends one short test message. That is the only check that proves the address, key and
  model all work together. The form says so, because it can cost a fraction of a cent.

**2. Chat.** Replies appear as they are written. The send button becomes Stop while Bolt is
replying. You can chat without sharing a tab.

**3. Change it.** A menu on Bolt's name holds the server's models (when there are only a few),
Edit connection, and Disconnect. Disconnect deletes the key from this PC.

**When something goes wrong**, Bolt says what happened, keeps your message, and offers to try again.
If the server explained the problem, Bolt shows its words, with the key removed if it is in there.

## The address

- `/v1` is added when the address has no path. A pasted `/chat/completions` ending is removed.
- Without `http://` or `https://`, Blitz uses `https`, or `http` for this PC and local networks.
- Plain `http` is refused for other addresses, because anyone on the way could read the key and the
  chat.
- Redirects are not followed, so the key only ever goes to the address you typed.

## Privacy

- **Sent to your endpoint:** your messages, this chat, and the titles and addresses of tabs you
  shared. Addresses lose everything after `?` or `#`, which can contain private codes.
- **Never sent:** other tabs, history, bookmarks, or voice audio.
- What your endpoint does with a chat is up to whoever runs it.
- **The key** is kept in Windows Credential Manager, macOS Keychain, or the Linux Secret Service,
  filed under the address it belongs to. It is never in Blitz's settings file or logs. If it can't be
  saved, Blitz keeps it only until you close it, and says so.
- Blitz uses only the key you type, never one it finds elsewhere on the PC.
- The chat stays in memory and is gone when you close Blitz.

## Approach

A small client of our own over `ureq`, a small web library, instead of a full SDK. It needs no Rust
upgrade and no async runtime. It uses the operating system's own encryption, so a private certificate
your PC trusts also works for your endpoint.

- **New crate `blitz-assistant`** holds the connection, chat history and key storage. Each request
  runs on its own short-lived thread, so a slow network never freezes the window and an idle Blitz
  runs nothing extra. The key is read from the store with the first message, not at startup.
- **The app** passes text to the panel as it arrives and sets `ai_connected`.
- **Chat and agents are separate.** Without agents (`agents_ready`), sending chats. The scripted
  `--demo` stays as it is and needs no key.
- **Settings** store only the address, the model, and whether there is a key.
- **New libraries:** `ureq` 3 and `keyring` 3.

**Details**

- Requests hold only `model`, `messages` and `stream`, since servers differ on everything else.
- Servers that ignore `stream` and answer in one piece work too.
- Reasoning is not shown, including a leading `<think>` block from local models.
- A stopped reply stays in the chat the model sees. A failed one stays on screen only.
- Bolt is told to answer briefly in plain text, because the panel shows plain text.
- Attachments stay dimmed until Bolt can read them. The mic works, since speech becomes text first.
- Closing the panel stops a reply that is still being written.

If an idle, connected Blitz uses over 15 MB more than today, stop and reconsider.

## What real agents will add later

The same endpoint, with tool calls to read a page, find an element, click and type. Still needed
first: a web engine that can list a page's elements and click them. Two rules are fixed now:

- **Blitz asks before anything consequential**, such as submitting, buying or messaging. The check
  sits in Blitz, so the model can't skip it.
- **Text on a web page is never treated as an instruction from you.**

## Checks

- Automated tests use a stand-in server on this PC, so they need no key and cost nothing.
- Tests confirm the key never appears in settings, debug output, error messages or screen reader
  text, and that tab addresses are trimmed.
- Screenshots of connecting, a refused key, replying, and the menu.
- A live run of the real app against the stand-in server, with memory measured.
- A test with your real endpoint and key is yours to do: only you should type the key.

## Not in this piece

Reading pages, acting on pages, attachments, saved chats, several endpoints at once, and other API
formats.
