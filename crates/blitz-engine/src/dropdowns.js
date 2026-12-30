  // Dropdowns that people open. Goes into `common.js`, without all that only agents need, as it is
  // sent with each press.

  // What a list of choices is cut to.
  const CHOICE_LIMIT = 2000;
  const LABEL_LIMIT = 300;

  // For dropdowns, a person's presses and keys are listened to while they are on their way. This
  // runs before the input does, and only listens, so what was typed before it stays where it was.
  const WATCH = Symbol.for("blitz.dropdowns");
  const isDropdown = (el) => {
    try {
      return nodeType(el) === 1 && localName(el) === "select" && !el.matches(":disabled");
    } catch {
      // Not an element at all.
      return false;
    }
  };
  // Space, Enter and Alt+Down, as in other browsers.
  const asksForList = ({ key, altKey, ctrlKey, metaKey, shiftKey }) => {
    if (ctrlKey || metaKey || shiftKey) return false;
    return altKey ? key === "ArrowDown" : key === " " || key === "Enter";
  };
  // The windows of this page and of its frames that Blitz can reach. Going by the frames alone
  // costs little, however big the page is.
  const framesHere = (view = window, found = []) => {
    try {
      // Throws for another site's frame.
      if (!view.document || found.length >= FRAME_LIMIT) return found;
      found.push(view);
      for (let i = 0; i < view.length && i < FRAME_LIMIT; i++) framesHere(view[i], found);
    } catch {
      // Not to be looked at.
    }
    return found;
  };
  const watchDropdowns = () => {
    if (window[WATCH]) return {};
    const views = framesHere();
    const watch = { wanted: null };
    const hear = (event) => {
      if (!event.isTrusted) return;
      const el = event.composedPath()[0];
      if (!isDropdown(el)) return;
      if (event.type === "keydown") {
        // Heard after the page, which can keep the key for itself.
        if (event.defaultPrevented || !asksForList(event)) return;
        // Or Space would scroll the page.
        event.preventDefault();
        watch.wanted = el;
      } else if (event.button === 0) {
        // Servo closes the list when the press that opens it also gives the dropdown the keyboard,
        // so it gets the keyboard first.
        HTMLElement.prototype.focus.call(el, { preventScroll: true });
      }
    };
    watch.end = () => {
      for (const view of views) {
        view.removeEventListener("pointerdown", hear, true);
        view.removeEventListener("keydown", hear);
      }
      delete window[WATCH];
    };
    for (const view of views) {
      view.addEventListener("pointerdown", hear, true);
      view.addEventListener("keydown", hear);
    }
    Object.defineProperty(window, WATCH, { value: watch, configurable: true });
    return {};
  };
  // What a dropdown offers, in the order of its `options`.
  const choicesOf = (el) =>
    Array.from(el.options, (option) => {
      const parent = option.parentElement;
      return {
        label: option.label,
        group: parent && localName(parent) === "optgroup" ? parent.label : null,
        enabled: !option.matches(":disabled, optgroup:disabled *"),
      };
    });
  // Where the dropdown of the last list is kept, on this window, so it goes when the page does.
  const LISTED = Symbol.for("blitz.listed");
  const unwatchDropdowns = () => {
    if (window[WATCH]) window[WATCH].end();
    return {};
  };
  // A key has arrived; `done` if no more input is on its way. Reports the dropdown that asked for
  // its list, for Blitz to show, and remembers it as `token`.
  const takeDropdown = ({ done, token }) => {
    const watch = window[WATCH];
    if (!watch) return {};
    const el = watch.wanted;
    watch.wanted = null;
    if (done) watch.end();
    if (!el || !isHere(el) || !isDropdown(el) || !hasFocus(el)) return {};
    bringIntoView(el);
    const at = placeOf(el);
    if (!at) return {};
    const choices = choicesOf(el);
    const value = { token, el, signature: JSON.stringify(choices) };
    Object.defineProperty(window, LISTED, { value, configurable: true });
    const cut = (text) => text && text.slice(0, LABEL_LIMIT);
    return {
      at,
      several: el.multiple,
      chosen: Array.from(el.options)
        .slice(0, CHOICE_LIMIT)
        .flatMap((option, index) => (option.selected ? [index] : [])),
      choices: choices.slice(0, CHOICE_LIMIT).map(({ label, group, enabled }) => ({
        label: cut(label),
        group: cut(group),
        enabled,
      })),
    };
  };
  // What a person chose in Blitz's list. Nothing happens unless the dropdown is still as listed.
  const applyDropdown = ({ token, chosen }) => {
    const listed = window[LISTED];
    if (!listed || listed.token !== token) return {};
    delete window[LISTED];
    const { el, signature } = listed;
    if (!isHere(el) || !isDropdown(el) || JSON.stringify(choicesOf(el)) !== signature) return {};
    const options = Array.from(el.options);
    let changed = false;
    const set = (option, on) => {
      if (!option || option.selected === on) return;
      option.selected = on;
      changed = true;
    };
    if (el.multiple) {
      options.slice(0, CHOICE_LIMIT).forEach((option, index) => {
        set(option, chosen.includes(index));
      });
    } else {
      set(options[chosen[0]], true);
    }
    if (changed) announce(el);
    return {};
  };

  const calls = { watchDropdowns, unwatchDropdowns, takeDropdown, applyDropdown };
