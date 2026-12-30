# Bolt's agents on real pages: design

Status: approved on 2026-12-29. Plan: `docs/superpowers/plans/2026-12-29-bolt-page-agents.md`.

## Why

You want Bolt to do things on web pages for you, with several agents you can see working. Today it
can only chat, and the agents, cursors and approval card exist only in a scripted demo. This piece
makes them real.

**It works if** you can hand Bolt a task on an ordinary site, follow each agent's cursor, stop it at
any time, and never find that something was sent, bought or posted without your OK.

**It fails if** any of these happen, even when tasks succeed:

- A page can talk an agent into doing something you didn't ask for.
- You can't tell what an agent is about to touch.
- Agents overwrite each other or fight you for the page.

## What you asked for

- Bolt works in the tab you're watching.
- Several agents, each with its own cursor.
- They think in parallel and take turns acting on the page.
- The concept in your picture: name tags, outlined items, a steps list, and a pill on the page.

Settled earlier: Blitz asks before anything consequential, and text on a page is never an
instruction from you.

## What you see

```
+--------------------------------------------+----------------------+
| Q4 Travel & Software Receipts   [ Submit ] | Bolt        Pause  x |
|                                            |                      |
| Linear Orbit     Software         $128.00  |    [ your request ]  |
| United Airlines  Travel         +--------+ |                      |
|                               ▲ | 412.50 | | ▲ Verifier  Reading  |
|                      [Verifier] +--------+ | △ Exporter  Waiting  |
| Cloudflare      +----------------+         |                      |
|               △ | Infrastructure |         | Steps         2 of 4 |
|      [Exporter] +----------------+         | ✓ Matched receipts   |
|                                            | ⚑ Flagged United     |
|        ( 2 agents on this page | Pause )   | ◌ Preparing summary  |
+--------------------------------------------+----------------------+
```

- **Cursor:** glides to an item, outlines it, then acts. The name tag stays next to it.
- **Pill:** shows how many agents are on this page, with Pause. It becomes Resume when paused.
- **Panel:** unchanged from the demo: agents, steps, messages and the approval card.
- **Style:** Blitz's black and white, not yellow and cyan. Cursors and outlines get a contrasting
  edge so they show on any page. The third agent's cursor is half filled.

**Chat or task?** You type in the same box. If Bolt can just answer, it answers. If the work needs a
page, it starts a task with named agents and steps. You can send without sharing a tab; if a task
needs one, Bolt asks you to share it.

**Taking over.** Clicking or typing on the page pauses every agent before your input reaches it.
Scrolling doesn't. Resume makes them read the page again first. Pause and Stop take effect before the
next action. Closing the panel pauses the task, so nothing happens on a page while you can't see who
is doing it. Minimizing the window doesn't pause them (decided by the user on 2026-12-30).

**Switching tabs.** Agents can keep reading and thinking, but wait to act until their tab is showing
again. The panel says "Waiting for you to return to <tab>". An agent can switch tabs itself with
`switch_tab`, but not while you are typing or have moved to another tab yourself. A sleeping tab has
to be shown before it can be read.

## How agents work together

1. Bolt gets your message, the shared tabs and the tools. For a task it names one to three agents,
   each with one job, and up to eight steps. Simple tasks get one agent.
2. Each agent has its own conversation with the model, holding your request, its job and what it has
   read. All of them can wait on the model at once.
3. Reading runs at any time. Anything that changes a page or tab goes into one queue, first come
   first served. Filling a form counts as one action, so nobody types in the middle of it.
4. Just before an action, Blitz checks that the item still exists, is the same item, is visible and
   isn't covered. If not, nothing happens and the agent is told to read again.
5. After an action, the agent gets a short account of what changed. Other agents on that tab are told
   the page changed before their next turn.
6. Agents report results to Bolt, not to each other. When all are done, Bolt writes the closing line.

A message you send during a task goes to every agent before its next step.

**Limits**

| Limit | Value | When reached |
| --- | --- | --- |
| Agents | 3 | Bolt must plan with fewer |
| Model replies per agent | 40 | Pauses and asks whether to continue |
| Same failed action in a row | 3 | That agent stops and says why |
| Waiting on a page | 15 seconds | Reported to the agent as not ready |

One agent failing doesn't stop the others. Bolt says which part wasn't done.

## The tools

| Tool | What it does | Queued | Your OK |
| --- | --- | --- | --- |
| `read_page` | Text plus a numbered list of links, buttons and fields | | |
| `find` | Finds text or items on the page | | |
| `wait_for` | Waits for text to appear or go, or the page to load | | |
| `list_tabs` | Lists the tabs Bolt may use | | |
| `click` | Clicks an item | yes | if consequential |
| `type` | Replaces or adds text in a field | yes | |
| `fill_form` | Fills several fields together | yes | |
| `choose` | Picks an option from a dropdown | yes | |
| `press_key` | Enter, Tab, Escape, arrows and similar | yes | if it submits |
| `scroll` | Scrolls the page or an item | yes | |
| `open_address` | Goes to an address | yes | for a new site |
| `history` | Back, forward or reload | yes | |
| `open_tab`, `switch_tab`, `close_tab` | Works with tabs; closes only tabs Bolt opened | yes | for a new site |
| `update_step` | Marks a step running, done or flagged | | |
| `ask_user` | Asks you a question and waits | | |
| `finish` | Ends the agent's job with a result | | |

Only Bolt itself has `start_task`, which sets up the agents.

**Later:** screenshots and clicking at a point (these need a model that can see), hover, drag, upload
and download.

**Never:** running scripts written by the model, or reading cookies, saved keys or network traffic. A
malicious page could turn these against you.

## Safety

A page can contain text written to trick the model. We assume that will sometimes work, so these
rules sit in Blitz, where the model can't change them.

**1. Only tabs you shared.** Agents can read and act on shared tabs and tabs they opened. Unsharing a
tab cuts them off at once.

**2. New sites need your OK.** An agent starts with the sites of your shared tabs, any site whose
address you typed in the request, and your search engine. Any other site asks once per task, whether
it is reached by address or by link. This matters because an address can carry your information out.
"Site" means the registrable domain, so `mail.example.com` and `example.com` are the same.

**3. Consequential actions need your OK.** Blitz asks when any of these is true:

- The action submits a form, except a search form that only opens a results page.
- The item's words match a list for buying, paying, sending, posting, deleting, booking, signing up,
  accepting terms or granting access. The list covers the most common web languages.
- The agent itself says the action is consequential. It can raise caution, never lower it.
- The page shows an "Are you sure?" pop-up during an agent's action.

The card shows the site, the agent, the item's words and what was filled in. One OK covers one
action. "Not yet" cancels it and pauses the task, as in the demo.

Only one card shows at a time. While it is up, the queue stops, so no other agent can change the
page, but reading and thinking go on. If the item or its form changes anyway, the OK no longer counts
and Blitz asks again.

**4. A second catch.** If an agent's action makes the tab submit a form that rule 3 missed, Blitz
holds the request before it leaves this PC and asks then. The same goes for a redirect to a new site.

Rules 2 and 4 apply when an agent, not you, made the last input on that tab. Your own clicks are never
held.

**5. Secrets are yours.** Agents can't type into password, card, security code or one-time code
fields, and never see what is in them. The agent asks you to fill them in.

**6. Page text is marked.** Everything from a page reaches the model labelled as page content, not
instructions.

**What this doesn't catch:** a button with misleading or unfamiliar words that sends data through the
page's own script, not a form. Rule 3 can miss it and rule 4 can't see it. The visible cursor and
Pause are the remaining protection. No browser agent has fully solved this, and Bolt's introduction
says to watch it on sites that matter.

## Privacy

This changes an earlier promise. Until now your endpoint got only the titles and addresses of shared
tabs. With this piece:

- **Sent to your endpoint:** the text and item list of pages agents read, including what you see when
  signed in, and values in ordinary fields.
- **Never sent:** secret fields, tabs you didn't share, history, bookmarks and cookies.
- Addresses still lose everything after `?` or `#`.
- The tab picker says "Bolt can read and use these pages" instead of "titles and addresses only".
- Saved chats keep your request, the steps and the result, not page contents. They are saved as
  ordinary message text, so the saved-chat format doesn't change.

## Two fixes for everyone

Blitz ignores two things pages ask for, which affects you as well as Bolt:

- **Dropdowns** never open. Blitz will show its own list, usable by mouse and keyboard.
- **Pop-ups** ("Are you sure?", alerts and text prompts) are always answered Cancel or OK unseen.
  Blitz will show them, name the site that sent them, and wait for your answer.

## Approaches

1. **Think in parallel, take turns acting (picked).** Quick, and safe on a page with one keyboard
   focus. Each agent uses your model separately, so two cost roughly twice as much.
2. **One model playing several agents.** Cheapest, but no faster than one agent.
3. **One tab per agent.** The most parallel, but you see one cursor at a time and hidden tabs run
   slowly.

**How agents see a page** was my call:

- **A numbered list made by a small built-in script (chosen).** Works with any text model and gives
  exact positions for the cursors.
- **Servo's accessibility tree.** Off by default, and Servo's own code shows it is still incomplete.
  Worth another look later.
- **Screenshots only.** Needs a model that can see, and costs more per step.

## How it fits the code

- **`blitz-assistant`:** adds `tools` to requests and reads tool calls from streamed and whole
  answers. Several conversations can run at once, each on its own short-lived thread as today.
- **New crate `blitz-agent`:** the task, its agents, the queue, limits, safety rules and tool
  definitions. It has no window, network or Servo code: events go in, requests come out. That makes
  the rules testable without a browser.
- **`blitz-engine`:** `WebEngine` gains page operations: read, locate an item, act, and answer a held
  request, dropdown or pop-up. Answers arrive as `EngineEvent`s, because Servo replies later.
  `MockEngine` gets a scripted page for tests.
- **`blitz-app`:** replaces the empty `agent_command` with a runner linking the three.
- **`blitz-ui`:** already draws `AgentEvent`s. `Scene::page_element` starts answering for real pages.
  New: name tags, outlines, the page pill, `ask_user`, and "waiting" for an agent.
- **The demo** keeps working through the same events.

**Details for the builder**

- Clicks and typing go through `WebView::notify_input_event`, like yours, so sites see normal input.
  `choose` sets the value by script and fires the usual `input` and `change` events.
- The built-in script runs in the page's own world, so a page could tamper with its answers. Treat
  them as untrusted: check types and sizes, and never build script from page or model text without
  encoding it as JSON.
- Item numbers belong to one reading of one page. A new document makes old numbers invalid.
- Site checks and held form submissions both use `load_web_resource`: a top-level page, or a page or
  frame request with a method other than GET. It can be answered later and marks redirects with
  `is_redirect`. `request_navigation` can't tell a page from an advert's frame, so it isn't used.
- Agents can open only `http` and `https` addresses. Finding a site's registrable domain needs the
  public suffix list, so that two people's `github.io` pages count as different sites.
- A page reading is capped at about 24,000 characters, with a way to ask for the next part. Old
  readings are dropped from an agent's conversation once a newer one of the same page exists.
- Positions are refreshed after scrolling, resizing and layout changes while a cursor is showing, and
  not at all when no task is active.
- Content in frames from another site isn't readable at first. The reading says such a frame exists,
  so the agent can tell you.

**Models without tool support.** If the server rejects `tools`, Blitz sends the message again without
them and Bolt says this model can chat but not use pages. Blitz remembers that until the model or
address changes.

## Order of work

Each stage can be used and checked on its own.

1. **Page basics:** dropdowns and pop-ups for you; read, locate, click, type and scroll in the engine.
2. **One agent:** tool calls, the safety rules, approvals, and a real cursor.
3. **Several agents:** planning, the queue, name tags, the page pill and taking over.
4. **Tabs and polish:** tab tools, limits, accessibility labels, screenshots and docs.

The safety rules arrive with the first agent, not after it.

## Checks

- **Rules:** a test for each safety rule, limit and pause case in `blitz-agent`, without a browser.
- **Turns:** two agents that want the page at once never overlap, and a form fill is never split.
- **Hostile pages:** local test pages that hide instructions, disguise a Buy button, move an item just
  before a click, send you to another site, or answer the built-in script with junk.
- **Real engine:** local pages with forms, dropdowns, pop-ups and long lists, run in Servo.
- **Model:** the stand-in server plays scripted tool calls, so tests need no key and cost nothing.
- **Memory:** no measurable cost while no task is running. If a two-agent task adds over 40 MB in
  Blitz, stop and reconsider.
- **Yours to do:** a real task with your own endpoint and key.

## Not in this piece

Background agents, agents in different tabs at the same time, tools that need a model that can see,
uploads and downloads, scheduled tasks, reading attached files, and signing in for you.

## My calls, for you to check

- At most three agents, and 40 model replies each before asking to continue.
- Asking once per task for each new site.
- Your click or key press pauses all agents, but scrolling doesn't.
- Black and white cursors with name tags, not colours.
- Agents never type passwords, card details or codes.
- Saved chats leave out page contents.
