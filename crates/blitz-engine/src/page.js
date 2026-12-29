// Reads pages for Bolt. Runs in the page's own world, so the page can break or fake anything here;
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

  const textOf = (root, limit) => {
    if (isInField(root)) return "";
    const out = writer(limit);
    let level = enter(root, null);
    // A label may be hidden and still name something.
    level.gone = false;
    for (let nodes = 0; level && nodes < 2000; nodes++) {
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
        if (out.add(node.data, 0) < node.data.length) break;
      }
    }
    return clean(out.text());
  };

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
  const wordsOf = (el, kind) => {
    const words = [];
    const labelled = attribute(el, "aria-labelledby");
    if (labelled) {
      const root = el.getRootNode();
      const parts = clean(labelled).split(" ").slice(0, 10);
      words.push(
        parts
          .map((id) => root.getElementById(id))
          .map((label) => (label ? textOf(label, 1000) : ""))
          .join(" "),
      );
    }
    words.push(attribute(el, "aria-label"));
    const labels = el.labels || [];
    const label = [];
    for (let i = 0; i < labels.length && i < 10; i++) label.push(textOf(labels[i], 1000));
    words.push(label.join(" "));
    if (localName(el) === "input") {
      if (kind === "button" && el.type !== "image") {
        words.push(el.value || (el.type === "button" ? "" : el.type));
      }
    } else {
      words.push(textOf(el, 1000));
    }
    const picture = kind === "link" || kind === "button" ? el.querySelector("img[alt]") : null;
    words.push(attribute(el, "alt") || (picture && attribute(picture, "alt")));
    words.push(attribute(el, "title"));
    words.push(attribute(el, "placeholder"));
    return words.map((word) => clean((word || "").slice(0, 1000)));
  };

  const SECRET_WORDS = new RegExp(
    "(^| )(card ?numbers?|cvc|cvv|security ?codes?|pass ?codes?|pins?|verification ?codes?|" +
      "pass ?words?|passwd|pwd|pass ?phrases?)[0-9]*( |$)",
  );
  const isSecret = (state, el, kind, words) => {
    if (kind !== "field" && kind !== "area" && kind !== "dropdown") return false;
    if (state.secrets.has(el)) return true;
    const secret =
      el.type === "password" ||
      clean(attribute(el, "autocomplete") || "")
        .toLowerCase()
        .split(" ")
        .some((word) =>
          /^(cc-.*|one-time-code|current-password|new-password)$/.test(word),
        ) ||
      [attribute(el, "name"), attribute(el, "id"), ...words].some((word) =>
        SECRET_WORDS.test(
          (word || "")
            .slice(0, 1000)
            .replace(/([a-z0-9])([A-Z])|([A-Z])([A-Z][a-z])/g, "$1$3 $2$4")
            .toLowerCase()
            .replace(/[^\p{L}\p{N}]+/gu, " ")
            .trim(),
        ),
      );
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

  // Whether a form that only opens a page is a search. Kept, as every field of a form asks.
  const searches = new Map();
  const isSearch = (form) => {
    if (role(form) === "search") return true;
    const fields = [];
    for (const el of formElements(form)) {
      if (el.type === "search") return true;
      const kind = kindOf(el);
      if (kind === "field" || kind === "area") fields.push(attribute(el, "name") || "");
    }
    return fields.length === 1 && /^(q|query|search|s)$/i.test(fields[0]);
  };
  // Whether using an item sends its form. For fields that is what Enter does.
  const submitsOf = (el, kind) => {
    const form = el.form;
    if (!form) return "no";
    let method = attribute(form, "method");
    if (kind === "button") {
      if (el.type !== "submit" && el.type !== "image") return "no";
      method = attribute(el, "formmethod") ?? method;
    } else if (kind !== "field" && kind !== "area") {
      return "no";
    }
    if (/^(post|dialog)$/i.test(method || "")) return "form";
    if (!searches.has(form)) searches.set(form, isSearch(form));
    return searches.get(form) ? "search" : "form";
  };

  const describe = (state, el) => {
    const kind = kindOf(el) || "other";
    const words = wordsOf(el, kind);
    const secret = isSecret(state, el, kind, words) || holdsSecret(state, el, kind);
    const { options, chosen } =
      kind === "dropdown" && !secret ? optionsOf(el) : { options: [], chosen: null };
    return {
      kind,
      name: (words.find((word) => word) || "").slice(0, NAME_LIMIT),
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
          size += item.name.length + (item.value || "").length + (item.destination || "").length;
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
  // An item's box from the top left of the whole page's view, also when it is inside frames.
  const placeOf = (el) => {
    const box = boxOf(el);
    if (!box) return null;
    let { left, top } = box;
    for (let frame = frameOf(ownerDocument(el)); frame; frame = frameOf(ownerDocument(frame))) {
      const outer = frame.getBoundingClientRect();
      left += outer.left + frame.clientLeft;
      top += outer.top + frame.clientTop;
    }
    return { x: left, y: top, w: box.width, h: box.height };
  };
  const isInView = (el) => {
    const { x, y, w, h } = placeOf(el);
    const across = x + w / 2;
    const down = y + h / 2;
    if (across < 0 || down < 0 || across >= innerWidth || down >= innerHeight) return false;
    // Something in front, or scrolled out of a box of its own.
    const box = boxOf(el);
    const top = el.getRootNode().elementFromPoint(
      box.left + box.width / 2,
      box.top + box.height / 2,
    );
    for (let at = top; at; at = around(at)) if (at === el) return true;
    return false;
  };
  const formOf = (state, el) => {
    const form = el.form || el.closest("form");
    const fields = [];
    if (!form) return fields;
    for (const control of formElements(form)) {
      if (fields.length === FIELD_LIMIT) break;
      const kind = kindOf(control);
      if (!kind || kind === "button") continue;
      const { name, value, secret } = describe(state, control);
      fields.push([name, secret ? "hidden" : value || ""]);
    }
    return fields;
  };
  const locate = ({ document: page, number }) => {
    const state = window[KEY];
    if (!state || state.page !== document || state.document !== page) return { fail: "Gone" };
    remember(state);
    const el = state.items.get(number);
    if (!el || !isHere(el)) return { fail: "Gone" };
    if (!isShown(el)) return { fail: "Hidden" };
    // Positions are asked for often, so leave a page alone that already shows the item.
    if (!isInView(el)) {
      el.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
      const { x, y, w, h } = placeOf(el);
      const left = x + w / 2;
      const top = y + h / 2;
      if (left < 0 || top < 0 || left >= innerWidth || top >= innerHeight) {
        scrollBy({ left: left - innerWidth / 2, top: top - innerHeight / 2, behavior: "instant" });
      }
    }
    return {
      document: state.document,
      item: { number, ...describe(state, el) },
      form: formOf(state, el),
      rect: placeOf(el),
    };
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

  try {
    return JSON.stringify(pack({ read, find, locate }[call](argument)));
  } catch {
    return '{"fail":"Broken"}';
  }
})
