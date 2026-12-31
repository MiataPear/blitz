# Container Queries Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Pages in Blitz can use CSS size container queries (`@container`, `cqw` and its relatives), so that Google's modern results page and other sites that rely on them are laid out correctly.

**Architecture:** Servo 0.9.0 already parses, stores and evaluates container queries, but compiles them out. We turn that on in altered copies of `stylo` and `servo-script`. In our existing copy of `servo-layout` we add what is missing: after each layout, record the size of every size container, restyle what is inside those that changed, and lay out again until nothing changes.

**Tech Stack:** Rust 1.92, Servo 0.9.0, Stylo 0.25.0.

**Spec:** the Design section below.

## Design

### Why

Google leaves room for its 64 px side strip with rules like `@container srp (min-width: 756px)`. Servo drops them, so the strip covers the search box and results. Shown on a saved copy of the page: with the same rules written as `@media`, results start at 170 px instead of 16. Upstream: issue servo/servo#43346 is open, and draft PR servo/servo#44083 has not moved since 2026-04-16. The draft measures boxes but never restyles after layout, so on its own it would use old or missing sizes.

### What works afterwards

- `container-type: inline-size | size`, `container-name`, `container`.
- `@container` with names, size features, `and`/`or`/`not`, nesting and comma-separated conditions.
- `cqw`, `cqh`, `cqi`, `cqb`, `cqmin`, `cqmax`.
- Scripts can read these rules (`cssRules`, `cssText`, `conditionText`) without a crash.

### What doesn't

- Style queries (`style(...)`) and scroll-state queries. No work goes into them.
- The JavaScript interface `CSSContainerRule`. A rule shows up as a `CSSSupportsRule` whose `type` is 0. A true interface needs a fourth copy, `servo-script-bindings` (4.8 MB).
- `contain` and `content-visibility`, which stay as Servo has them.

### How a layout goes

1. Style and lay out as now. A container that was never measured has no size: its queries don't match, and `cq*` units fall back to the viewport, as the standard says.
2. If any size container exists, walk the elements from the top. Compare each container's content box with the size stored on it, and store the new one.
3. Below the outermost containers whose size changed, mark everything for restyling. Don't look deeper there in this round: inner sizes will change anyway.
4. If anything was marked, style and lay out again, then go to 2. Stop after 10 extra rounds, keep the last layout and log it.

A container's size may not depend on its contents, or this could go back and forth. So size containment (Task 3) is required, not optional.

**First measurement:** the styles from round 1 were never shown. Restyling from them would start transitions, and Google does animate `grid-template-columns`. So the first time a container is measured, the style data below it is thrown away instead, and the next round styles it from nothing.

**Where the size lives:** in an atomic slot on Stylo's `ElementDataWrapper`, next to its cell and not inside `ElementData`. While an element's `::before` is styled, that element's own data is mutably borrowed, so reading a field inside it would panic. This also saves a copy of `servo-layout-api`.

### Costs

- Copies in `vendor/` grow from about 2.7 MB to about 22 MB (`stylo` 5.8 MB and `servo-script` 13 MB, about 1,200 files).
- With each new Servo version, the changes must be made again until Servo does this itself.
- Pages with containers are styled and laid out at least twice on first load. Pages without them pay for one check of a flag.

### Another route: Google only

A page script through Servo's `UserContentManager` could rewrite `@container srp` to `@media` on Google's results pages. It needs no new copies and is a few dozen lines. It works only because Google's container is as wide as the window, helps no other site, and breaks whenever Google renames things. It has only been tried on a saved page.

## Global Constraints

- Work on branch `feature/container-queries`, cut from `frontend`. Nothing is pushed or merged without the user's approval, and never to `main` directly.
- Every change in `vendor/` has a comment that starts with `Blitz:` and a row in `vendor/README.md`.
- First commit each copy unaltered, without `.cargo-ok`, `.cargo_vcs_info.json`, `Cargo.lock` and `Cargo.toml.orig`. Alter it in a later commit, so the difference can be read.
- Anything that starts Servo or Blitz runs through `servo_test` from `scripts/check.sh`, on the desktop nobody sees. It turns its arguments into one string: put addresses into a script file instead.
- Open Google one page at a time, and never try to get past its robot check.
- `cargo fmt --all -- --check` and both clippy commands in `scripts/check.sh` pass.
- Commit messages end with the attribution line in use for the session.

**Stop and report to the user, instead of pressing on, if:**

- after Task 4 a test page still changes size back and forth, or crashes;
- memory for a tab rises by more than 40 MB on a page without containers;
- Wikipedia or GitHub looks different from before, or loads more than 10% slower (middle of 5 runs).

## Review Focus

1. **Two cards with the same class but different widths.** Stylo may hand one card's styles to the other. Each must follow its own width. (Task 4)
2. **Transitions inside a container on first load.** The page must appear in its final place, not slide there. (Task 4)
3. **A script that lists all style rules**, as many sites and page-reading tools do. Today that is `unimplemented!()`, which takes the page down. (Task 1)
4. **Asking for a size right after changing it**, as in `box.style.width = '300px'; child.offsetWidth`. The answer must already follow the new width. (Task 2)
5. **A container that is hidden, removed, or stops being one.** The rules must stop applying, without a panic. (Task 4)

## Facts this plan relies on

Read from the sources, not yet tried:

- `stylo/stylesheets/rule_parser.rs:285` and `stylo/values/specified/length.rs:191-196` allow `@container` and the units only with `cfg!(feature = "gecko")`. The preference `layout.css.container-queries.enabled` switches only the two properties.
- `servo-script/layout_dom/servo_dangerous_style_element.rs:466`: `query_container_size` is `todo!()`.
- `servo-script/dom/css/cssrule.rs:156` and `:268`: `Container(_) => unimplemented!()`.
- `CSSConditionRule` is `[Abstract]`, so it can't be created by itself.
- `servo-layout/layout_impl.rs:1303`, `restyle_and_build_trees`, has several early returns. Some follow a partial layout (`LayoutRoot::try_layout`) and need measuring too.
- `stylo/style_adjuster.rs` works out containment only for Gecko. Layout must read `container_type` itself.
- `stylo/sharing/checks.rs`, `parents_allow_sharing`, lets cousins share styles when their parents do.

## Files

| File | Responsibility |
| --- | --- |
| `vendor/stylo` (new copy) | Reads the rules and units, holds each element's measured size, never shares styles between containers |
| `vendor/servo-script` (new copy) | Hands the measured size to Stylo, shows the rules to scripts |
| `vendor/servo-layout/container_queries.rs` (new) | Finds containers, measures them, marks what to restyle |
| `vendor/servo-layout/layout_impl.rs` | The rounds |
| `vendor/servo-layout/{layout_box_base,formatting_contexts,style_ext}.rs` | Size containment |
| `crates/blitz-engine/src/servo_backend.rs` | The preference and the browser name |
| `crates/blitz-engine/tests/servo_containers.rs` (new) | Our tests, on a real Servo |
| `crates/blitz-engine/tests/wpt/` (new) | A chosen set of the official browser tests |

---

### Task 1: The rules are read, and scripts can list them

**Files:**
- Create: `vendor/stylo`, `vendor/servo-script`, `crates/blitz-engine/tests/servo_containers.rs`
- Modify: `Cargo.toml`, `scripts/check.sh`, `vendor/README.md`, `crates/blitz-engine/src/servo_backend.rs`

**Interfaces:**
- Produces, in `stylo/data.rs`:
  - `ElementDataWrapper::container_size(&self) -> Size2D<Option<Au>>`
  - `ElementDataWrapper::set_container_size(&self, size: Size2D<Option<Au>>)`
- Produces, in `servo_containers.rs`: `fn ask(page: &str, script: &str) -> String`, which loads the page in the one Servo of the test program and returns what the script gives back.

- [ ] **Step 1: Copy both crates unaltered**, add them to `[patch.crates-io]`, and run `cargo build -p blitz-engine --features servo-backend`. Expected: it builds. If Cargo now shows their warnings, allow them in each `lib.rs`, as was done for `servo-paint`. Commit.

- [ ] **Step 2: Write the failing tests** in `servo_containers.rs`. It is one `#[ignore = "starts Servo"]` test that goes through named cases, because Servo starts once per process. Serve pages from a local address, as `servo_page.rs` does.

| Case | Page | Script | Expected |
| --- | --- | --- | --- |
| rules are listed | `@container srp (min-width: 500px) { p { color: red } }` | `const r = document.styleSheets[0].cssRules[0]; [r.type, r.conditionText, r.cssRules.length].join('\|')` | `0\|srp (min-width: 500px)\|1` |
| a name alone matches | `body { container: srp / inline-size } @container srp { p { width: 100px } }` | `p.offsetWidth` | `100` |
| an unknown name doesn't | the same, with `@container other` | `p.offsetWidth` | not `100` |
| the units are known | `p { width: 10cqw }` | `CSS.supports('width', '10cqw')` | `true` |

- [ ] **Step 3: Run it.** `servo_test cargo test -p blitz-engine --features servo-backend --test servo_containers -- --ignored`. Expected: FAIL on every case but the third.

- [ ] **Step 4: Alter Stylo.** Replace `cfg!(feature = "gecko")` by `crate::pref!("layout.css.container-queries.enabled", gecko = true)` for `"container"` and the six units. Add the slot: one `AtomicU64` that holds two `i32`s of `Au`, with `i32::MIN` for `None`, and starts as none/none.

- [ ] **Step 5: Alter servo-script.** `query_container_size` returns none/none for `display: contents` and the slot's value otherwise. `CSSSupportsRule` holds `enum ConditionSource { Supports(Arc<SupportsRule>), Container(Arc<ContainerRule>) }`. `ty()`, `get_css()`, `get_condition_text()` and `update_rule()` follow it, and `cssrule.rs` uses it in both places.

- [ ] **Step 6: Set `layout_css_container_queries_enabled: true`** in `servo_backend.rs`, beside the masking switch. The browser name stays for now.

- [ ] **Step 7: Run the test again.** Expected: PASS. Also run `servo_masks`. Add the new test to `check.sh` and both crates to `vendor/README.md`. Commit.

### Task 2: Containers are measured, and pages follow

**Files:**
- Create: `vendor/servo-layout/container_queries.rs`
- Modify: `vendor/servo-layout/layout_impl.rs`, `traversal.rs`, `lib.rs`; `servo_containers.rs`

**Interfaces:**
- Consumes: the slot from Task 1.
- Produces: `pub(crate) fn measure_containers(root: ServoLayoutElement<'_>) -> bool`, true if something needs another round.

- [ ] **Step 1: Add the failing cases.** The view is 1000 px wide.

| Case | What it checks | Expected |
| --- | --- | --- |
| wide enough | body is the container, `min-width: 756px` sets `p` to 100px | `100` |
| too narrow | the same with `min-width: 5000px` | not `100` |
| nearest container | a 600px container inside body, `max-width: 700px` | applies inside only |
| three deep | each container's width comes from a query on the one outside it | innermost is right |
| units | `10cqi` in a 600px container | `60` |
| padding | a 600px container (`content-box`) with 50px padding, `width: 600px` query | applies |
| asked at once | `box.style.width = '300px'; p.offsetWidth` | follows 300px |
| positioned | the container is `position: absolute` and only its width changes | follows |
| the window | resize the view from 1000 to 600 | follows |

- [ ] **Step 2: Run.** Expected: every sized case FAILS.

- [ ] **Step 3: Write `measure_containers`.** Walk flat-tree children. The size is the content box of the first box fragment that isn't an inline box, and none/none without a box. For a changed container:
  - never measured before: `clear_descendant_data`, and damage `RestyleDamage::reconstruct()` on the container;
  - otherwise: hint `RestyleHint::restyle_subtree()`.

  Then set the dirty-descendants flag on every ancestor, and skip what is below.

- [ ] **Step 4: Skip the walk without containers.** `RecalcStyle` sets an `AtomicBool` on `LayoutThread` when it styles an element whose `container_type` is a size container. While it is false, `measure_containers` isn't called.

- [ ] **Step 5: Add the rounds.** Move the part of `restyle_and_build_trees` from the style traversal to the end into `fn style_and_layout_once(...)`, with the same return type. Around it, loop with `const MAX_CONTAINER_ROUNDS: usize = 10`:
  - measure whenever a round returned `ReflowPhasesRun::RanLayout`, on any return path;
  - start later rounds at the root element, without damage from a changed device;
  - join the phases of all rounds, and join `IFrameSizes` so that later rounds win;
  - keep `changed_web_fonts` from the stylist update, which happens once.

- [ ] **Step 6: Run.** Expected: PASS. Then run `servo_page`, which must pass unchanged. Commit.

### Task 3: A container's size doesn't depend on its contents

**Files:**
- Modify: `vendor/servo-layout/style_ext.rs`, `layout_box_base.rs`, `formatting_contexts.rs`; `vendor/stylo/properties/longhands.toml`; `servo_containers.rs`

- [ ] **Step 1: Add the failing cases.**

| Case | Expected |
| --- | --- |
| a floated `inline-size` container with a 300px child and no width | width `0` |
| `container-type: size` with a 300px high child and no height | height `0` |
| `inline-size` with a 300px high child | height `300` |
| a floated container whose query makes its child wider | one stable width, no log line about too many rounds |
| a container beside a float | sits next to it, as an independent box |
| `container-type` set to `size` by a script | height becomes `0` |
| the same three sizes as a flex item and as a grid item | as above |

- [ ] **Step 2: Run.** Expected: FAIL.

- [ ] **Step 3: Implement.**
  - `style_ext.rs`: `fn contains_inline_size(&self) -> bool` and `fn contains_block_size(&self) -> bool`, from `container_type`. `establishes_block_formatting_context` returns true for size containers, at its note about CSS Contain.
  - `layout_box_base.rs`: `inline_content_sizes` gives zero sizes for contained boxes, before it looks in its cache. Replaced elements keep theirs.
  - `formatting_contexts.rs`: `layout_and_is_cached` sets `content_block_size` to zero for `size`, before the result is cached.
  - `longhands.toml`: `servo_restyle_damage = "rebuild_box"` for `container-type`.

- [ ] **Step 4: Run.** Expected: PASS, with `servo_page` and `servo_masks`. Commit.

### Task 4: Changes, look-alikes and transitions

**Files:**
- Modify: `vendor/stylo/sharing/checks.rs`, `servo_containers.rs`, and wherever a case fails

- [ ] **Step 1: Add the cases.**

| Case | Expected |
| --- | --- |
| two `.card` containers, 200px and 600px, same contents, `min-width: 400px` | only the second changes |
| the same with 40 cards of alternating widths | each follows its own |
| `transition: width 5s` on something a query sizes, read right after load | the final width |
| the container is resized afterwards | a transition runs |
| `display: none` on the container and back | right again |
| the container is removed, or loses `container-type` | the rules stop applying |
| `::before` of the container itself, and of a child | both follow the container: a box can be the container of its own `::before` |
| a child is added by a script to a measured container | right at once |
| text and a child node added while the query changes `display` | no panic |
| an iframe inside a container | gets its new size |

- [ ] **Step 2: Run.** Expected: at least the two card cases FAIL.

- [ ] **Step 3: Fix sharing.** In `parents_allow_sharing`, after the check for siblings, return false if the parent's style has `SELF_OR_ANCESTOR_HAS_SIZE_CONTAINER_TYPE`.

- [ ] **Step 4: Fix what else fails**, each at its cause, one change at a time. After three failed attempts at one case, stop and report.

- [ ] **Step 5: Run everything from Tasks 1 to 4.** Expected: PASS. Commit.

### Task 5: The official browser tests

**Files:**
- Create: `crates/blitz-engine/tests/wpt/README.md`, the test files, `tests/servo_wpt.rs`
- Modify: `scripts/check.sh`

- [ ] **Step 1: Copy from web-platform-tests**, at one named commit, with its BSD license: `resources/testharness.js`, `css/css-conditional/container-queries/support/cq-testcommon.js`, and these from that folder:
  `at-container-parsing`, `at-container-serialization`, `container-computed`, `container-inheritance`, `container-inner-at-rules`, `container-name-invalidation`, `container-nested`, `container-selection`, `container-size-invalidation`, `container-size-nested-invalidation`, `container-type-invalidation`, `container-type-layout-invalidation`, `container-units-basic`, `container-units-invalidation`, `deep-nested-inline-size-containers`, `display-none`, `nested-query-containers`, `query-content-box`, `query-evaluation`, `size-container-no-principal-box`, `size-feature-evaluation`, `style-not-sharing-float`.

- [ ] **Step 2: Write `servo_wpt.rs`**, `#[ignore = "starts Servo"]`. It serves the folder from a local address, loads each page, and collects results with `add_completion_callback`. `tests/wpt/expected-failures.txt` lists known failures as `file | test name | reason`. The test fails if anything else fails, and if a listed one passes.

- [ ] **Step 3: Run and sort the failures.** Fix those about size queries. List those about style queries, the missing `CSSContainerRule` interface, or things Servo lacks elsewhere, each with its reason. Show the user the count of passed and listed tests.

- [ ] **Step 4: Add it to `check.sh`, run, commit.**

### Task 6: The modern Google, checked on real sites

**Files:**
- Modify: `crates/blitz-engine/src/servo_backend.rs`, `vendor/README.md`, `docs/architecture.md`

- [ ] **Step 1: Before switching, measure** load time and memory (5 runs each) for Wikipedia's article on Rust, `github.com/servo/servo` and a plain local page, with a build of `frontend` and with this branch. Keep pictures of each. Compare with the limits in Global Constraints.

- [ ] **Step 2: Replace `compatibility_user_agent`** by Servo's own name, `UserAgentPlatform::default().to_user_agent_string()`. That is the name the earlier trial was done with. `BLITZ_USER_AGENT` still overrides it. The old name was a teammate's deliberate choice because container queries were missing: say so in the commit message.

- [ ] **Step 3: Look at real pages**, in views of 1440x773 and 1000x700: Google's home, results, images and a results page after resizing; Wikipedia; GitHub; YouTube. On the results page, the search box, tabs and first result must start right of 64 px. Measure that with `getBoundingClientRect`, not only by eye.

- [ ] **Step 4: Run the whole of `scripts/check.sh`.** Expected: "All local checks passed!"

- [ ] **Step 5: Write down in `vendor/README.md`** what each copy changes, and that a Servo version which closes issue 43346 makes the `stylo` and `servo-script` copies unnecessary. Commit. Show the user the pictures and numbers, and ask before pushing.
