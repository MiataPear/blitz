// Reads and acts on pages for Bolt. Runs in the page's own world, so the page can break or fake anything here;
// `page.rs` checks every answer. Always returns a JSON string. Values of secret fields stay here.
(function (call, argument) {
  "use strict";

  const TEXT_LIMIT = 24000;
  const NODE_LIMIT = 20000;
  const FIND_NODE_LIMIT = 100000;
  const FIND_LIMIT = 50;
  const FRAME_LIMIT = 50;
  // In milliseconds. The page can do nothing else while this runs.
  const READ_TIME = 1000;
  const FIND_TIME = 4000;
  const NAME_LIMIT = 120;
  // What a list of choices is cut to.
  const CHOICE_LIMIT = 2000;
  const LABEL_LIMIT = 300;
  const LONG_LIMIT = 2000;
  const OPTION_LIMIT = 500;
  const FIELD_LIMIT = 200;
  // All the text of one reading's items, so that the answer stays under the size `page.rs` takes.
  const ITEMS_LIMIT = 500000;

  // A field named "id" or "firstChild" hides that property of its form, so read these through the
  // prototype.
  const getter = (owner, name) => {
    const read = Object.getOwnPropertyDescriptor(owner.prototype, name).get;
    return (target) => read.call(target);
  };
  const nodeType = getter(Node, "nodeType");
  const firstChild = getter(Node, "firstChild");
  const nextSibling = getter(Node, "nextSibling");
  const parentNode = getter(Node, "parentNode");
  const ownerDocument = getter(Node, "ownerDocument");
  const isConnected = getter(Node, "isConnected");
  const baseURI = getter(Node, "baseURI");
  const localName = getter(Element, "localName");
  const shadowRoot = getter(Element, "shadowRoot");
  const assignedSlot = getter(Element, "assignedSlot");
  const documentElement = getter(Document, "documentElement");
  const defaultView = getter(Document, "defaultView");
  const pageTitle = getter(Document, "title");
  const formElements = getter(HTMLFormElement, "elements");
  const attribute = (el, name) => Element.prototype.getAttribute.call(el, name);

  const clean = (text) => String(text).replace(/\s+/g, " ").trim();
  const frameOf = (doc) => {
    const view = doc && defaultView(doc);
    return view ? view.frameElement : null;
  };

  // The registry: item numbers, which last as long as the page does.
  const KEY = Symbol.for("blitz.page");
  const registry = (fresh) => {
    let state = window[KEY];
    if (!state || state.page !== document) {
      state = {
        page: document,
        document: fresh,
        last: 0,
        numbers: new WeakMap(),
        items: new Map(),
        // Fields that were secret once. "Show password" buttons turn them into plain ones.
        secrets: new WeakSet(),
      };
      Object.defineProperty(window, KEY, { value: state, configurable: true });
    }
    // Let go of items the page has removed. They keep their number if they come back.
    for (const [number, el] of state.items) {
      if (!isConnected(el)) state.items.delete(number);
    }
    remember(state);
    return state;
  };
  // Note every password field, wherever it is, before the page can turn it into a plain one.
  const remember = (state) => {
    for (const root of rootsIn(documentElement(document))) {
      for (const el of root.querySelectorAll("input")) {
        if (el.type === "password") state.secrets.add(el);
      }
    }
  };
  const register = (state, el) => {
    let number = state.numbers.get(el);
    if (!number) {
      number = ++state.last;
      state.numbers.set(el, number);
    }
    state.items.set(number, el);
    return number;
  };

  // What is shown.
  const styleOf = (el) => defaultView(ownerDocument(el)).getComputedStyle(el);
  const isClosed = (el) => localName(el) === "details" && attribute(el, "open") === null;
  const isFolded = (el) => {
    const parent = parentNode(el);
    if (!parent || nodeType(parent) !== 1 || !isClosed(parent)) return false;
    return parent.querySelector(":scope > summary") !== el;
  };
  const hides = (el, style) => style.display === "none" || isFolded(el);
  // The element around this one as shown, going through slots, shadow roots and frames.
  const around = (el) => {
    const parent = assignedSlot(el) || parentNode(el);
    if (!parent) return null;
    if (nodeType(parent) === 11) return parent.host || null;
    return nodeType(parent) === 9 ? frameOf(parent) : parent;
  };
  const isInHidden = (el) => {
    for (; el; el = around(el)) if (hides(el, styleOf(el))) return true;
    return false;
  };
  // The largest box of an item. A link can wrap over lines, or hold only a floating picture.
  const boxOf = (el) => {
    const largest = (rects) => {
      let best = null;
      for (let i = 0; i < rects.length && i < 50; i++) {
        const rect = rects[i];
        if (rect.width <= 0 || rect.height <= 0) continue;
        if (!best || rect.width * rect.height > best.width * best.height) best = rect;
      }
      return best;
    };
    let best = largest(el.getClientRects());
    let child = el.firstElementChild;
    for (let i = 0; !best && child && i < 20; i++, child = child.nextElementSibling) {
      best = largest(child.getClientRects());
    }
    return best;
  };
  const isShown = (el) =>
    !isInHidden(el) && styleOf(el).visibility === "visible" && boxOf(el) !== null;

  // Collects text, with runs of spaces as one.
  const writer = (limit) => {
    let text = "";
    let gap = "";
    const part = (kind) => {
      if (kind === "\n" || !gap) gap = kind;
    };
    return {
      text: () => text,
      gap: part,
      // Adds all of `mark`, or nothing if it doesn't fit.
      mark(mark) {
        const lead = text ? gap : "";
        if (text.length + lead.length + mark.length > limit) return false;
        text += lead + mark;
        gap = " ";
        return true;
      },
      // Adds `data` from `at` on, and returns where it had to stop.
      add(data, at) {
        const words = /\s+|\S+/g;
        words.lastIndex = at;
        for (let match; (match = words.exec(data)); ) {
          const word = match[0];
          if (!word.trim()) {
            part(" ");
            continue;
          }
          const lead = text ? gap : "";
          if (text.length + lead.length + word.length > limit) {
            // Only a word longer than a whole reading is split, and never inside a character.
            if (text) return match.index;
            const half = /[\ud800-\udbff]/.test(word[limit - 1]);
            text = word.slice(0, half ? limit - 1 : limit);
            return match.index + text.length;
          }
          text += lead + word;
          gap = "";
        }
        return data.length;
      },
    };
  };

  // Walking a page. Each level holds the element around it and what comes next in it.
  const SILENT = new Set([
    "script", "style", "noscript", "template", "textarea", "select", "datalist",
    "title", "object", "canvas", "video", "audio",
  ]);
  const editable = (el) =>
    /^(|true|plaintext-only)$/i.test(attribute(el, "contenteditable") ?? "no") ||
    role(el) === "textbox";
  const role = (el) => (attribute(el, "role") || "").trim().toLowerCase().split(/\s+/)[0];
  const isFrame = (el) => localName(el) === "iframe" || localName(el) === "frame";
  // Whether a frame holds, or is about to hold, another site's page.
  const isForeign = (frame) => {
    const inner = frame.contentDocument;
    if (!inner) return true;
    const loading = inner.URL === "about:blank" && /^https?:/.test(frame.src);
    return loading && new URL(frame.src).origin !== location.origin;
  };
  const enter = (el, parent) => {
    const level = {
      el,
      parent,
      node: null,
      list: null,
      gone: undefined,
      style: null,
      // What fields hold is their value, not text of the page.
      silent: (parent && parent.silent) || SILENT.has(localName(el)) || editable(el),
      // The item's name already said it.
      said: Boolean(parent && parent.said),
      item: parent ? parent.item : null,
      block: false,
    };
    const shadow = shadowRoot(el);
    if (shadow) {
      level.node = firstChild(shadow);
    } else if (isFrame(el)) {
      const inner = el.contentDocument;
      level.node = inner ? documentElement(inner) : null;
    } else {
      level.node = firstChild(el);
      if (localName(el) === "slot") {
        const assigned = el.assignedNodes();
        if (assigned.length) level.list = Array.from(assigned).reverse();
      }
    }
    return level;
  };
  const step = (level) => {
    if (level.list) return level.list.pop() || null;
    const node = level.node;
    if (node) level.node = nextSibling(node);
    return node;
  };
  const look = (level) => (level.style ||= styleOf(level.el));
  const isGone = (level) => {
    if (level.gone === undefined) {
      const parent = level.parent;
      const inGone = parent ? parent.gone ?? isInHidden(parent.el) : isInHidden(level.el);
      level.gone = inGone || hides(level.el, look(level));
    }
    return level.gone;
  };
  const showsText = (level) =>
    !level.silent &&
    !level.said &&
    !isGone(level) &&
    look(level).visibility === "visible" &&
    !isClosed(level.el);
  // Marks where lines and columns begin and end.
  const space = (level, out) => {
    const display = look(level).display;
    level.block = !/^(inline|contents|ruby|none)/.test(display);
    if (level.block) out.gap(display === "table-cell" ? " " : "\n");
    if (localName(level.el) === "br") out.gap("\n");
  };

  // `root` with every open shadow root and same-site frame inside it. Quick, as it runs on every
  // request.
  const rootsIn = (root) => {
    const roots = [root];
    for (const at of roots) {
      for (const el of at.querySelectorAll("*")) {
        const shadow = shadowRoot(el);
        if (shadow) roots.push(shadow);
      }
      for (const frame of at.querySelectorAll("iframe, frame")) {
        const inner = frame.contentDocument && documentElement(frame.contentDocument);
        if (inner) roots.push(inner);
      }
    }
    return roots;
  };
  // Whether an element is part of what a field holds.
  const isInField = (el) => {
    for (; el; el = around(el)) if (SILENT.has(localName(el)) || editable(el)) return true;
    return false;
  };

  const textOfInfo = (root, limit) => {
    if (isInField(root)) return { text: "", cut: false };
    const out = writer(limit);
    let cut = false;
    let level = enter(root, null);
    // A label may be hidden and still name something.
    level.gone = false;
    let nodes = 0;
    for (; level && nodes < 2000; nodes++) {
      const node = step(level);
      if (!node) {
        if (level.block) out.gap("\n");
        level = level.parent;
      } else if (nodeType(node) === 1) {
        const inner = enter(node, level);
        if (inner.silent || isGone(inner)) continue;
        space(inner, out);
        level = inner;
      } else if (nodeType(node) === 3 && showsText(level)) {
        if (out.add(node.data, 0) < node.data.length) {
          cut = true;
          break;
        }
      }
    }
    if (level && nodes >= 2000) cut = true;
    return { text: clean(out.text()), cut };
  };
  const textOf = (root, limit) => textOfInfo(root, limit).text;

  // What an item is.
  const ROLES = {
    button: "button",
    link: "link",
    checkbox: "checkbox",
    radio: "radio",
    textbox: "field",
    tab: "other",
    menuitem: "other",
    option: "other",
    combobox: "other",
  };
  const kindOf = (el) => {
    switch (localName(el)) {
      case "a":
        if (attribute(el, "href") !== null) return "link";
        break;
      case "button":
        return "button";
      case "textarea":
        return "area";
      case "select":
        return "dropdown";
      case "input":
        switch (el.type) {
          case "hidden":
            return null;
          case "submit":
          case "button":
          case "reset":
          case "image":
            return "button";
          case "checkbox":
          case "radio":
            return el.type;
          case "file":
            return "other";
          default:
            return "field";
        }
    }
    const named = role(el);
    if (named !== "textbox" && editable(el)) return "area";
    if (named === "textbox" && attribute(el, "aria-multiline") === "true") return "area";
    return Object.hasOwn(ROLES, named) ? ROLES[named] : null;
  };

  // Everything that says what an item is, in the order its name is picked from.
  const cleanWord = (word, extraCut = false) => {
    const text = word || "";
    const cut = extraCut || text.length > 4000;
    const cleaned = clean(cut ? text.slice(0, 4000) : text);
    return { text: cleaned, cut: cut || cleaned.length > NAME_LIMIT };
  };
  const wordsOf = (el, kind) => {
    const words = [];
    const labelled = attribute(el, "aria-labelledby");
    if (labelled) {
      const root = el.getRootNode();
      const allIds = clean(labelled).split(" ").filter(Boolean);
      let cut = allIds.length > 10;
      const parts = allIds.slice(0, 10).map((id) => {
        const label = root.getElementById(id);
        if (!label) return "";
        const info = textOfInfo(label, 1000);
        cut ||= info.cut;
        return info.text;
      });
      words.push(cleanWord(parts.join(" "), cut));
    } else {
      words.push(cleanWord(""));
    }
    words.push(cleanWord(attribute(el, "aria-label")));
    const labels = el.labels || [];
    let labelCut = labels.length > 10;
    const label = [];
    for (let i = 0; i < labels.length && i < 10; i++) {
      const info = textOfInfo(labels[i], 1000);
      labelCut ||= info.cut;
      label.push(info.text);
    }
    words.push(cleanWord(label.join(" "), labelCut));
    if (localName(el) === "input") {
      if (kind === "button" && el.type !== "image") {
        words.push(cleanWord(el.value || (el.type === "button" ? "" : el.type)));
      } else {
        words.push(cleanWord(""));
      }
    } else {
      const info = textOfInfo(el, 1000);
      words.push(cleanWord(info.text, info.cut));
    }
    const picture = kind === "link" || kind === "button" ? el.querySelector("img[alt]") : null;
    words.push(cleanWord(attribute(el, "alt") || (picture && attribute(picture, "alt"))));
    words.push(cleanWord(attribute(el, "title")));
    words.push(cleanWord(attribute(el, "placeholder")));
    return words;
  };

  // The words for secrets, which `page.rs` puts here from the list in `blitz_core::secrets`. That
  // has the same rules in Rust, so change both together.
  const SECRETS = "THE SECRETS";
  const unseen = /[\p{Default_Ignorable_Code_Point}\p{Co}]/gu;
  const wordsIn = (text) =>
    text
      .normalize("NFKC")
      .toLowerCase()
      .normalize("NFD")
      .replace(/\p{M}+/gu, "")
      .split(/[^\p{L}\p{N}]+/u)
      .filter(Boolean);
  // Names in code with spaces between their words: "cardNo" is "card No".
  const apart = (text) => text.replace(/([a-z0-9])(?=[A-Z])|([A-Z])(?=[A-Z][a-z])/g, "$1$2 ");
  // Made when the first field asks. Entries go without their spaces, with how many words they have.
  let lookups = null;
  const lookup = () => {
    if (lookups) return lookups;
    const table = (entries) => new Map(
      entries.map((entry) => {
        const words = wordsIn(entry);
        return [words.join(""), words.length];
      }),
    );
    const twins = new Map(
      SECRETS.twins.flatMap(([latin, others]) => Array.from(others, (other) => [other, latin])),
    );
    lookups = {
      twins,
      any: table(SECRETS.entries.map(([entry]) => entry)),
      card: table(SECRETS.entries.filter(([, isCard]) => isCard).map(([entry]) => entry)),
      expiry: table(SECRETS.expiry),
    };
    return lookups;
  };
  // Whether some words in a row of `text` are one of `entries`, written with spaces or without, and
  // also as in "password2" and "cardNumbers".
  const hasEntry = (text, entries) => {
    const most = Math.max(...entries.values());
    return [text, apart(text)].some((text) => {
      const words = wordsIn(text);
      return words.some((_, at) => {
        let run = "";
        for (let count = 1; count <= most && at + count <= words.length; count++) {
          run += words[at + count - 1];
          const bare = run.replace(/[0-9]+$/, "");
          const known = [run, bare, bare.replace(/s$/, "")];
          if (known.some((run) => count <= (entries.get(run) ?? 0))) return true;
        }
        return false;
      });
    });
  };
  // What a field is called in every place that can say it, each also with letters that only look
  // Latin made Latin, and backwards if it turns its text around.
  const callsOf = (el, words) =>
    [attribute(el, "name"), attribute(el, "id"), ...words.map((word) => word.text)].flatMap(
      (word) => {
        const text = (word || "").slice(0, 1000);
        const ways = text.includes("\u202e") ? [text, Array.from(text).reverse().join("")] : [text];
        return ways.flatMap((way) => {
          const seen = way.replace(unseen, "").normalize("NFKC");
          const latin = Array.from(seen, (c) => lookup().twins.get(c) ?? c).join("");
          return latin === seen ? [seen] : [seen, latin];
        });
      },
    );
  const fillsIn = (el) =>
    clean(attribute(el, "autocomplete") || "").toLowerCase().split(" ");
  // Whether a card is asked for next to `el`: in its form, or on the page if it is in none.
  const isByCard = (el) => {
    const fields = el.form ? formElements(el.form) : el.getRootNode().querySelectorAll("input");
    return Array.from(fields).slice(0, FIELD_LIMIT).some((field) => {
      const kind = field !== el && kindOf(field);
      return (
        (kind === "field" || kind === "area") &&
        (fillsIn(field).some((word) => word.startsWith("cc-")) ||
          callsOf(field, wordsOf(field, kind)).some((call) => hasEntry(call, lookup().card)))
      );
    });
  };
  const isSecret = (state, el, kind, words) => {
    if (kind !== "field" && kind !== "area" && kind !== "dropdown") return false;
    if (state.secrets.has(el)) return true;
    let secret =
      el.type === "password" ||
      fillsIn(el).some((word) =>
        /^(cc-.*|one-time-code|current-password|new-password)$/.test(word),
      );
    if (!secret) {
      const calls = callsOf(el, words);
      secret =
        calls.some(
          (call) =>
            SECRETS.anywhere.some((entry) => call.toLowerCase().includes(entry)) ||
            hasEntry(call, lookup().any),
        ) ||
        (calls.some((call) => hasEntry(call, lookup().expiry)) && isByCard(el));
    }
    if (secret) state.secrets.add(el);
    return secret;
  };
  // An editable part of a page can hold other fields, and its text includes theirs.
  const holdsSecret = (state, el, kind) => {
    if (kind !== "field" && kind !== "area") return false;
    return rootsIn(el).some((root) =>
      Array.from(root.querySelectorAll("*")).some((inner) => {
        const kind = kindOf(inner);
        return kind && isSecret(state, inner, kind, wordsOf(inner, kind));
      }),
    );
  };

  // The options of a dropdown, and which of them are chosen.
  const optionsOf = (el) => {
    const options = [];
    const chosen = [];
    for (const option of el.querySelectorAll("option")) {
      if (options.length === OPTION_LIMIT) break;
      const text = clean(option.text).slice(0, NAME_LIMIT);
      options.push(text);
      if (option.selected) chosen.push(text);
    }
    return { options, chosen: chosen.join(", ").slice(0, LONG_LIMIT) };
  };

  const valueOf = (el, kind) => {
    switch (kind) {
      case "checkbox":
      case "radio":
        return (localName(el) === "input" ? el.checked : attribute(el, "aria-checked") === "true")
          ? "checked"
          : "unchecked";
      case "field":
      case "area": {
        const plain = localName(el) === "input" || localName(el) === "textarea";
        return String(plain ? el.value : el.innerText).slice(0, LONG_LIMIT);
      }
      default:
        return null;
    }
  };

  // Resolve relative URLs against `document.baseURI` (honoring `<base href>`).
  const docBase = () => {
    try {
      return baseURI(document) || location.href;
    } catch {
      return location.href;
    }
  };
  // `HTMLFormElement.prototype.elements` omits `<input type="image">`, so include image inputs
  // owned by `form` (including external `form="id"`) sorted in document order.
  const formControls = (form) => {
    const seen = new Set();
    const all = [];
    const add = (el) => {
      if (el && !seen.has(el)) {
        seen.add(el);
        all.push(el);
      }
    };
    for (const el of formElements(form)) add(el);
    const scope = form.getRootNode && form.getRootNode();
    if (scope && scope.querySelectorAll) {
      for (const img of scope.querySelectorAll('input[type="image"]')) {
        if (img.form === form) add(img);
      }
    }
    if (all.length > 1) {
      all.sort((a, b) => {
        const pos = a.compareDocumentPosition(b);
        if (pos & 2) return 1;
        if (pos & 4) return -1;
        return 0;
      });
    }
    return all;
  };
  // The form's default button: the first submit/image button in tree order (matching HTML/Servo,
  // including disabled buttons).
  const defaultButtonOf = (form) => {
    for (const el of formControls(form)) {
      if (
        (localName(el) === "button" || localName(el) === "input") &&
        (el.type === "submit" || el.type === "image")
      ) {
        return el;
      }
    }
    return null;
  };
  // Where an item's form submits, resolved against document.baseURI and stripped of query/fragment.
  const formActionOf = (el, kind) => {
    const form = el.form || (el.closest && el.closest("form"));
    if (!form) return null;
    if (kind === "button" && el.type !== "submit" && el.type !== "image") return null;
    let raw = null;
    if (kind === "button") {
      raw = attribute(el, "formaction");
    } else if (kind === "field" || kind === "area") {
      const def = defaultButtonOf(form);
      if (def) raw = attribute(def, "formaction");
    }
    if (raw === null) raw = attribute(form, "action");
    if (raw === null) raw = location.href;
    let url = raw;
    try {
      url = new URL(raw, docBase()).href;
    } catch {
      // Keep raw string if unparseable.
    }
    return String(url).split(/[?#]/)[0].slice(0, LONG_LIMIT);
  };
  // Whether a form that only opens a page is a plain single-field search. Kept, as every field of
  // a form asks. Hidden inputs, image inputs, extra controls, non-text/search inputs, or named
  // buttons disqualify it.
  const searches = new Map();
  const isSearch = (form) => {
    const hasSearchRole = role(form) === "search";
    const fields = [];
    let hasSearchInput = false;
    for (const el of formControls(form)) {
      const tag = localName(el);
      if (tag === "input" && (el.type === "hidden" || el.type === "image")) return false;
      const kind = kindOf(el);
      if (!kind) continue;
      if (kind === "button") {
        if (attribute(el, "name")) return false;
        continue;
      }
      if (kind !== "field") return false;
      if (tag !== "input") return false;
      const rawType = attribute(el, "type");
      if (rawType !== null && !/^(search|text)$/i.test(rawType.trim())) return false;
      if (el.type === "search") hasSearchInput = true;
      fields.push(attribute(el, "name") || "");
    }
    if (fields.length !== 1) return false;
    return hasSearchRole || hasSearchInput || /^(q|query|search|s)$/i.test(fields[0]);
  };
  // Whether using an item sends its form. For fields that is what Enter does.
  const submitsOf = (el, kind) => {
    const form = el.form;
    if (!form) return "no";
    let method = attribute(form, "method");
    if (kind === "button") {
      if (el.type !== "submit" && el.type !== "image") return "no";
      method = attribute(el, "formmethod") ?? method;
    } else if (kind === "field" || kind === "area") {
      const def = defaultButtonOf(form);
      if (def) method = attribute(def, "formmethod") ?? method;
    } else {
      return "no";
    }
    if (/^(post|dialog)$/i.test(method || "")) return "form";
    const target = formActionOf(el, kind);
    if (target) {
      try {
        if (new URL(target, docBase()).origin !== location.origin) return "form";
      } catch {
        return "form";
      }
    }
    if (!searches.has(form)) searches.set(form, isSearch(form));
    return searches.get(form) ? "search" : "form";
  };

  const describe = (state, el) => {
    const kind = kindOf(el) || "other";
    const words = wordsOf(el, kind);
    const secret = isSecret(state, el, kind, words) || holdsSecret(state, el, kind);
    const { options, chosen } =
      kind === "dropdown" && !secret ? optionsOf(el) : { options: [], chosen: null };
    const picked = words.find((word) => word.text) || { text: "", cut: false };
    // Check visible text separately (own text / input value, else label, else alt) so a liar
    // button with aria-label="Continue" and text "Buy now" exposes both.
    const visible = [words[3], words[2], words[4]].find((word) => word && word.text) || null;
    const visibleDiffers = Boolean(
      visible && visible.text.toLowerCase() !== picked.text.toLowerCase(),
    );
    const nameTruncated = Boolean(picked.cut || (visibleDiffers && visible.cut));
    return {
      kind,
      name: picked.text.slice(0, NAME_LIMIT),
      visible_name: visibleDiffers ? visible.text.slice(0, NAME_LIMIT) : null,
      name_truncated: nameTruncated,
      value: secret ? null : chosen ?? valueOf(el, kind),
      options,
      secret,
      submits: submitsOf(el, kind),
      destination:
        kind === "link" && typeof el.href === "string" ? el.href.slice(0, LONG_LIMIT) : null,
    };
  };

  // The requests.

  // A place on a page counts every node as one, plus the length of its text. That makes it quick to
  // skip to `from` without asking what is shown on the way.
  const read = ({ fresh, from }) => {
    const state = registry(fresh);
    const out = writer(TEXT_LIMIT);
    const items = [];
    const frames = [];
    let size = 0;
    let place = 0;
    let nodes = 0;
    let began = 0;
    let next = null;
    let level = enter(documentElement(document), null);
    while (level) {
      const node = step(level);
      if (!node) {
        if (level.block) out.gap("\n");
        level = level.parent;
        continue;
      }
      const type = nodeType(node);
      const start = place;
      place += 1 + (type === 3 ? node.data.length : 0);
      const inner = type === 1 ? enter(node, level) : null;
      if (place <= from) {
        level = inner || level;
        continue;
      }
      began ||= Date.now();
      if (nodes === NODE_LIMIT || (nodes && Date.now() - began > READ_TIME)) {
        next = start;
        break;
      }
      nodes++;
      if (type === 3 && showsText(level)) {
        const stopped = out.add(node.data, Math.max(0, from - start - 1));
        if (stopped < node.data.length) {
          next = start + 1 + stopped;
          break;
        }
      }
      if (!inner) continue;
      if (!isGone(inner)) {
        space(inner, out);
        const visible = look(inner).visibility === "visible";
        if (visible && !level.silent && kindOf(node) && boxOf(node)) {
          const item = describe(state, node);
          const number = register(state, node);
          size +=
            item.name.length +
            (item.visible_name || "").length +
            (item.value || "").length +
            (item.destination || "").length;
          for (const option of item.options) size += option.length;
          const mark = `[${number} ${item.kind}] ${item.name}`.trim();
          if ((items.length && size > ITEMS_LIMIT) || !out.mark(mark)) {
            next = start;
            break;
          }
          items.push({ number, ...item });
          inner.said ||= textOf(node, 1000) === item.name;
        }
        if (visible && isFrame(node) && isForeign(node) && boxOf(node)) {
          const address = String(node.src).split(/[?#]/)[0].slice(0, LONG_LIMIT);
          if (frames.length < FRAME_LIMIT) frames.push(address);
        }
      }
      level = inner;
    }
    return {
      document: state.document,
      url: location.href.slice(0, LONG_LIMIT),
      title: clean(pageTitle(document)).slice(0, LONG_LIMIT),
      text: out.text(),
      items,
      next,
      hidden_frames: frames,
    };
  };

  // Items whose words match, and the elements around matching text.
  const find = ({ fresh, text }) => {
    const state = registry(fresh);
    const wanted = clean(text).toLowerCase();
    const found = new Set();
    const add = (el) => {
      if (!found.has(el) && isShown(el)) found.add(el);
    };
    // The end of the text so far, as a match can run over several elements.
    let tail = "";
    let level = wanted ? enter(documentElement(document), null) : null;
    const began = Date.now();
    for (let nodes = 0; level && nodes < FIND_NODE_LIMIT && found.size < FIND_LIMIT; nodes++) {
      if (Date.now() - began > FIND_TIME) break;
      const node = step(level);
      if (!node) {
        level = level.parent;
      } else if (nodeType(node) === 1) {
        const inner = enter(node, level);
        if (!level.silent && kindOf(node)) {
          inner.item = node;
          const item = describe(state, node);
          const words = [item.name, item.value || "", ...item.options];
          if (words.some((word) => clean(word).toLowerCase().includes(wanted))) add(node);
        }
        level = inner;
      } else if (nodeType(node) === 3 && !level.silent) {
        const run = (tail + node.data).replace(/\s+/g, " ").toLowerCase();
        const match = run.includes(wanted);
        if (match && !isClosed(level.el)) add(level.item || level.el);
        tail = match || wanted.length === 1 ? "" : run.slice(1 - wanted.length);
      }
    }
    return {
      document: state.document,
      items: Array.from(found, (el) => ({ number: register(state, el), ...describe(state, el) })),
    };
  };

  // Whether an item is still on this page. One in a removed frame isn't.
  const isHere = (el) => {
    for (; el && isConnected(el); el = frameOf(ownerDocument(el))) {
      if (ownerDocument(el) === document) return true;
    }
    return false;
  };
  // Where the page in a frame begins, inside the frame's border and padding.
  const insideOf = (frame) => {
    const box = frame.getBoundingClientRect();
    const style = styleOf(frame);
    return {
      left: box.left + frame.clientLeft + (parseFloat(style.paddingLeft) || 0),
      top: box.top + frame.clientTop + (parseFloat(style.paddingTop) || 0),
    };
  };
  // An item's box from the top left of the whole page's view, also when it is inside frames.
  const placeOf = (el) => {
    const box = boxOf(el);
    if (!box) return null;
    let { left, top } = box;
    for (let frame = frameOf(ownerDocument(el)); frame; frame = frameOf(ownerDocument(frame))) {
      const inside = insideOf(frame);
      left += inside.left;
      top += inside.top;
    }
    return { x: left, y: top, w: box.width, h: box.height };
  };
  const middleOf = (el) => {
    const { x, y, w, h } = placeOf(el);
    return { x: x + w / 2, y: y + h / 2 };
  };
  const isOnScreen = ({ x, y }) => x >= 0 && y >= 0 && x < innerWidth && y < innerHeight;
  // What a click at a point of the whole page's view would hit, going into shadow roots and frames.
  const hitAt = ({ x, y }) => {
    let hit = document.elementFromPoint(x, y);
    for (let i = 0; hit && i < 100; i++) {
      let inner = null;
      const shadow = shadowRoot(hit);
      if (shadow) {
        inner = shadow.elementFromPoint(x, y);
        if (inner && inner.getRootNode() !== shadow) inner = null;
      } else if (isFrame(hit) && !isForeign(hit)) {
        const { left, top } = insideOf(hit);
        x -= left;
        y -= top;
        inner = hit.contentDocument.elementFromPoint(x, y);
      }
      if (!inner) break;
      hit = inner;
    }
    return hit;
  };
  // Whether using what was hit uses `el`: it is the item, inside it, or its label. Another item
  // inside is not, nor is a frame.
  const reaches = (hit, el) => {
    const holdsText = editable(el);
    for (let at = hit; at && ownerDocument(at) === ownerDocument(el); at = around(at)) {
      if (at === el || (localName(at) === "label" && at.control === el)) return true;
      if (isFrame(at) || (!holdsText && kindOf(at))) return false;
    }
    return false;
  };
  const scrolls = (el, way) => /^(auto|scroll)$/.test(styleOf(el)[way]);
  // Servo sends a click to a frame even if something else of its page lies over it, unless that can
  // scroll. This is the frame that takes a click meant for `el`, if one does.
  const frameUnder = (el, { x, y }) => {
    const frames = [null];
    for (let at = el; (at = frameOf(ownerDocument(at))); ) frames.unshift(at);
    let doc = document;
    for (const frame of frames) {
      const hits = Array.from(doc.elementsFromPoint(x, y));
      const taker = hits.find(
        (hit) => isFrame(hit) || scrolls(hit, "overflowX") || scrolls(hit, "overflowY"),
      );
      if (taker && isFrame(taker) && taker !== frame) return taker;
      if (!frame) break;
      const { left, top } = insideOf(frame);
      x -= left;
      y -= top;
      doc = frame.contentDocument;
    }
    return null;
  };
  const isInView = (el) => {
    const middle = middleOf(el);
    return isOnScreen(middle) && reaches(hitAt(middle), el);
  };
  // Positions are asked for often, so leave a page alone that already shows the item.
  const bringIntoView = (el) => {
    if (isInView(el)) return;
    el.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
    const middle = middleOf(el);
    if (isOnScreen(middle)) return;
    scrollBy({
      left: middle.x - innerWidth / 2,
      top: middle.y - innerHeight / 2,
      behavior: "instant",
    });
  };
  // What an item's form holds, with one field more than is ever shown if there are too many.
  // `ignored` picks fields whose value doesn't matter.
  const formOf = (state, el, ignored = () => false) => {
    const form = el.form || el.closest("form");
    const fields = [];
    if (!form) return fields;
    for (const control of formElements(form)) {
      if (fields.length > FIELD_LIMIT) break;
      const kind = kindOf(control);
      if (!kind || kind === "button") continue;
      const { name, value, secret } = describe(state, control);
      fields.push([name, ignored(control) ? "" : secret ? "hidden" : value || ""]);
    }
    return fields;
  };

  // Ends a request with a reason that `page.rs` knows.
  const stop = (fail, by) => {
    throw { stopped: { fail, by } };
  };
  const stateOf = (page) => {
    const state = window[KEY];
    if (!state || state.page !== document || state.document !== page) stop("Gone");
    return state;
  };
  const itemAt = (state, number) => {
    const el = state.items.get(number);
    if (!el || !isHere(el)) stop("Gone");
    return el;
  };
  const locate = ({ document: page, number }) => {
    const state = stateOf(page);
    remember(state);
    const el = itemAt(state, number);
    if (!isShown(el)) stop("Hidden");
    bringIntoView(el);
    const item = { number, ...describe(state, el) };
    return {
      document: state.document,
      item,
      form: formOf(state, el).slice(0, FIELD_LIMIT),
      form_action: formActionOf(el, item.kind),
      rect: placeOf(el),
    };
  };

  // Acting. Each action is a few requests with real input between them, and each looks again at
  // whether the item is still what was seen. Input goes where the page has things by then, so a
  // guard also looks at the events themselves.

  // Everything `Seen` says about an item, to compare.
  const FACTS = [
    "kind",
    "name",
    "visible_name",
    "name_truncated",
    "value",
    "options",
    "secret",
    "submits",
    "destination",
  ];
  const factsOf = (item, form, formAction = null) =>
    JSON.stringify(pack([...FACTS.map((fact) => item[fact]), form, formAction]));
  const looksOf = (state, el, ignored = () => false) => {
    // Kept only for one look, as a guard lasts longer than one request.
    searches.clear();
    const item = describe(state, el);
    if (ignored(el)) item.value = null;
    return factsOf(item, formOf(state, el, ignored), formActionOf(el, item.kind));
  };
  // The item, if it is exactly as it was seen.
  const seenItem = (seen, mayBeSecret) => {
    const state = stateOf(seen.document);
    remember(state);
    const el = itemAt(state, seen.number);
    searches.clear();
    const item = describe(state, el);
    if (item.secret && !mayBeSecret) stop("Secret");
    if (!isShown(el)) stop("Hidden");
    const form = formOf(state, el);
    // The person was shown only a part of it.
    if (form.length > FIELD_LIMIT) stop("Broken");
    const formAction = formActionOf(el, item.kind);
    if (factsOf(item, form, formAction) !== factsOf(seen, seen.form, seen.form_action ?? null)) {
      stop("Changed");
    }
    return { state, el };
  };
  const checkUsable = (el, action) => {
    const kind = kindOf(el);
    if (el.matches(":disabled")) stop("Broken");
    if (action !== "type") return;
    // Servo can't type into editable parts of a page yet, nor into sliders and colours.
    const plain = localName(el) === "textarea" || localName(el) === "input";
    if (!plain || (kind !== "field" && kind !== "area")) stop("Broken");
    if (el.readOnly || el.type === "range" || el.type === "color") stop("Broken");
  };
  // What to call something that lies over an item.
  const coverName = (hit, el) => {
    for (let at = hit; at; at = around(at)) {
      for (let inner = el; inner; inner = around(inner)) if (inner === at) return "";
      const found = wordsOf(at, kindOf(at) || "other").find((word) => word.text);
      if (found) return found.text.slice(0, NAME_LIMIT);
    }
    return "";
  };
  const checkUncovered = (el, point) => {
    const hit = isOnScreen(point) ? hitAt(point) : null;
    if (!hit) stop("Hidden");
    if (!reaches(hit, el)) stop("Covered", coverName(hit, el));
    const frame = frameUnder(el, point);
    if (frame) stop("Covered", coverName(frame, el));
  };
  const prepare = (seen, action) => {
    const { state, el } = seenItem(seen);
    checkUsable(el, action);
    bringIntoView(el);
    const point = middleOf(el);
    checkUncovered(el, point);
    return { state, el, point };
  };

  // Listens for the next event of each of `types` on every page Blitz can reach here. One that isn't
  // for the item, or comes when the item has changed, is stopped, and so are those after it. The
  // last of `types`, or a type for the second time, ends it: that is someone else's input. `act`
  // names the action it is for.
  const guard = (state, el, act, types) => {
    unguard(state);
    // A checkbox or radio is switched before anyone hears of the click.
    const switches = (control) =>
      control === el ||
      (el.type === "radio" &&
        control.type === "radio" &&
        control.form === el.form &&
        attribute(el, "name") &&
        attribute(control, "name") === attribute(el, "name"));
    const isSwitch = localName(el) === "input" && (el.type === "checkbox" || el.type === "radio");
    const before = looksOf(state, el);
    const switched = isSwitch ? looksOf(state, el, switches) : null;
    const isFine = (event) => {
      if (!isHere(el) || el.matches(":disabled")) return false;
      if (!reaches(event.composedPath()[0], el)) return false;
      if (isSwitch && event.type === "click") return looksOf(state, el, switches) === switched;
      return looksOf(state, el) === before;
    };
    const views = rootsIn(documentElement(document))
      .filter((root) => nodeType(root) === 1)
      .map((root) => defaultView(ownerDocument(root)));
    const last = types.at(-1);
    const watch = {
      act,
      last,
      views,
      heard: new Set(),
      bad: false,
      value: null,
      dropped: false,
      end: null,
    };
    const hear = (event) => {
      if (!event.isTrusted) return;
      if (watch.heard.has(event.type)) return watch.end();
      watch.heard.add(event.type);
      try {
        watch.bad ||= !isFine(event);
      } catch {
        watch.bad = true;
      }
      if (watch.bad) {
        event.preventDefault();
        event.stopImmediatePropagation();
      }
      if (event.type === last) watch.end();
    };
    watch.end = () => {
      for (const view of views) {
        for (const type of types) view.removeEventListener(type, hear, true);
      }
    };
    for (const view of views) {
      for (const type of types) view.addEventListener(type, hear, true);
    }
    state.guard = watch;
    return watch;
  };
  const unguard = (state) => {
    if (state && state.guard) state.guard.end();
  };

  const PRESS = ["pointerdown", "mousedown"];
  const CLICK = [...PRESS, "pointerup", "mouseup", "click"];

  // Where to click an item.
  const target = ({ seen, action }) => prepare(seen, action).point;
  // The mouse is there now, and the page may have answered to that.
  const aim = ({ act, seen, action, point }) => {
    const { state, el } = seenItem(seen);
    checkUsable(el, action);
    checkUncovered(el, point);
    guard(state, el, act, CLICK);
    return {};
  };
  // Whether the mouse went down on the item, and may come up there.
  const pressed = ({ seen, action, point }) => {
    const watch = stateOf(seen.document).guard;
    const fine = !watch.bad && watch.heard.has("mousedown");
    // Until the checks are through. It also stops the mouse coming up elsewhere.
    watch.bad = true;
    for (const type of PRESS) watch.heard.add(type);
    if (!fine) stop("Changed");
    const { el } = seenItem(seen);
    checkUsable(el, action);
    checkUncovered(el, point);
    watch.bad = false;
    return {};
  };
  // Whether the last input came, and was for the item. It can go to another site's page, where
  // nothing can be heard of it.
  const landed = ({ document: page }) => {
    const state = stateOf(page);
    unguard(state);
    const { bad, heard, last } = state.guard;
    if (bad || !heard.has(last)) stop("Changed");
    return {};
  };
  // Ends the guard of an action whose input will never come, or swaps it to drop only one stray
  // off-target pointerup/mouseup while letting a person's press or key pass straight through.
  const release = ({ act, afterUp }) => {
    const state = window[KEY];
    const watch = state && state.guard;
    if (!watch || watch.act !== act) return {};
    if (watch.dropped) {
      if (!afterUp) unguard(state);
      return {};
    }
    unguard(state);
    if (!afterUp) return {};
    const UP = ["pointerup", "mouseup"];
    const seen = new Set();
    const drop = (event) => {
      if (!event.isTrusted) return;
      if (PRESS.includes(event.type)) return watch.end();
      if (seen.has(event.type)) return watch.end();
      seen.add(event.type);
      event.preventDefault();
      event.stopImmediatePropagation();
      if (event.type === "mouseup") watch.end();
    };
    const views = watch.views || [];
    watch.dropped = true;
    watch.end = () => {
      for (const view of views) {
        for (const type of [...PRESS, ...UP]) view.removeEventListener(type, drop, true);
      }
    };
    for (const view of views) {
      for (const type of [...PRESS, ...UP]) view.addEventListener(type, drop, true);
    }
    return {};
  };

  const hasFocus = (el) => {
    let at = document.activeElement;
    for (let i = 0; at && at !== el && i < 100; i++) {
      const shadow = shadowRoot(at);
      const inner = shadow || (isFrame(at) && !isForeign(at) ? at.contentDocument : null);
      at = inner && inner.activeElement;
    }
    return at === el;
  };
  // Gets a clicked field ready, and gives what to type into it.
  const select = ({ act, seen, text, replace }) => {
    const { state, el } = seenItem(seen);
    checkUsable(el, "type");
    if (!hasFocus(el)) stop("Changed");
    const value = String(el.value);
    let typed = text;
    if (replace) {
      el.select();
    } else {
      try {
        el.setSelectionRange(value.length, value.length);
      } catch {
        // Numbers and addresses don't say where their cursor is, so type all of it again.
        el.select();
        typed = value + text;
      }
    }
    guard(state, el, act, ["beforeinput"]).value = value;
    return { text: typed };
  };
  // Whether the text is in the field now.
  const typed = ({ document: page, number, text, replace }) => {
    const state = stateOf(page);
    unguard(state);
    const watch = state.guard;
    // Asked first, as text that went elsewhere must not pass for done because the field is gone.
    if (watch.bad || (text && !watch.heard.has("beforeinput"))) stop("Changed");
    const value = String(itemAt(state, number).value);
    const fine = text
      ? value.includes(text) && (replace || value !== watch.value)
      : value === (replace ? "" : watch.value);
    if (!fine) stop("Broken");
    return {};
  };

  const focus = ({ act, seen }) => {
    const { el } = prepare(seen);
    el.focus();
    if (!hasFocus(el)) stop("Broken");
    // The page may have answered to that.
    guard(seenItem(seen).state, el, act, ["keydown"]);
    return {};
  };
  // The last look before a key or text goes to whatever has the keyboard. The page may have moved it
  // since, also to another site's page.
  const ready = ({ seen, action }) => {
    const { state, el } = seenItem(seen);
    checkUsable(el, action);
    if (!hasFocus(el) || state.guard.bad || state.guard.heard.size) stop("Changed");
    return {};
  };

  // Tell the page of a choice, as a browser does, though to it these events are not the person's.
  const announce = (el) => {
    const { Event } = defaultView(ownerDocument(el));
    el.dispatchEvent(new Event("input", { bubbles: true, composed: true }));
    el.dispatchEvent(new Event("change", { bubbles: true }));
  };
  const choose = ({ seen, option: wanted }) => {
    const { el } = prepare(seen);
    if (localName(el) !== "select") stop("Broken");
    const same = (text) => clean(text).toLowerCase() === clean(wanted).toLowerCase();
    const matches = Array.from(el.querySelectorAll("option")).filter(
      (option) =>
        !option.matches(":disabled, optgroup:disabled *") &&
        // Long ones are cut in what agents read.
        (same(option.text) || same(clean(option.text).slice(0, NAME_LIMIT))),
    );
    if (!matches.length) stop("NoSuchOption");
    // Two that read the same but mean different things.
    if (matches.some((option) => option.value !== matches[0].value)) stop("Broken");
    if (matches.some((option) => option.selected)) return {};
    matches[0].selected = true;
    announce(el);
    return {};
  };

  const scrollScreens = (box, down) => {
    if (!Number.isFinite(down)) stop("Broken");
    box.scrollBy({ top: down * box.clientHeight, behavior: "instant" });
  };
  const scroll = ({ seen, down }) => {
    const { el } = seenItem(seen, true);
    let at = el;
    for (; at; at = around(at)) {
      if (at.scrollHeight <= at.clientHeight) continue;
      if (at === ownerDocument(at).scrollingElement) break;
      if (scrolls(at, "overflowY")) break;
    }
    scrollScreens(at || document.scrollingElement, down);
    return {};
  };
  const scrollPage = ({ down }) => {
    scrollScreens(document.scrollingElement, down);
    return {};
  };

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

  // Older libraries give arrays and objects a `toJSON` that spoils them, and half a character is
  // not valid JSON.
  const pack = (value) => {
    if (typeof value === "string") return value.toWellFormed();
    if (value === null || typeof value !== "object") return value;
    for (const key of Object.keys(value)) value[key] = pack(value[key]);
    value.toJSON = undefined;
    return value;
  };

  const calls = {
    read, find, locate, target, aim, pressed, landed, release, select, typed, focus, ready, choose,
    scroll, scrollPage, watchDropdowns, unwatchDropdowns, takeDropdown,
    applyDropdown,
  };
  // Whether a new page has taken this one's place. `window` is then the new one, and if that is
  // another site's, looking at anything in it throws.
  const isReplaced = () => {
    try {
      return window.document !== document;
    } catch {
      return true;
    }
  };
  try {
    // A new page has nothing at all for a moment.
    if (isReplaced() || !documentElement(document)) stop("NotReady");
    return JSON.stringify(pack(calls[call](argument)));
  } catch (error) {
    try {
      if (error.stopped) return JSON.stringify(pack(error.stopped));
    } catch {
      // The page threw something odd.
    }
    return '{"fail":"Broken"}';
  }
})
