// What the scripts have in common that Blitz runs in pages. `page.rs` puts `page.js` or `dropdowns.js` in the
// marked place. They run in the page's own world, so the page can break or fake anything here; `page.rs` checks
// every answer. Always returns a JSON string. Values of secret fields stay here.
(function (call, argument) {
  "use strict";
  const FRAME_LIMIT = 50;

  // A field named "id" or "firstChild" hides that property of its form, so read these through the
  // prototype.
  const getter = (owner, name) => {
    const read = Object.getOwnPropertyDescriptor(owner.prototype, name).get;
    return (target) => read.call(target);
  };
  const nodeType = getter(Node, "nodeType");
  const parentNode = getter(Node, "parentNode");
  const ownerDocument = getter(Node, "ownerDocument");
  const isConnected = getter(Node, "isConnected");
  const localName = getter(Element, "localName");
  const shadowRoot = getter(Element, "shadowRoot");
  const assignedSlot = getter(Element, "assignedSlot");
  const documentElement = getter(Document, "documentElement");
  const defaultView = getter(Document, "defaultView");
  const attribute = (el, name) => Element.prototype.getAttribute.call(el, name);
  const frameOf = (doc) => {
    const view = doc && defaultView(doc);
    return view ? view.frameElement : null;
  };

  // What is shown.
  const styleOf = (el) => defaultView(ownerDocument(el)).getComputedStyle(el);
  // The element around this one as shown, going through slots, shadow roots and frames.
  const around = (el) => {
    const parent = assignedSlot(el) || parentNode(el);
    if (!parent) return null;
    if (nodeType(parent) === 11) return parent.host || null;
    return nodeType(parent) === 9 ? frameOf(parent) : parent;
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

  // Ends a request with a reason that `page.rs` knows.
  const stop = (fail, by) => {
    throw { stopped: { fail, by } };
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

  // Tell the page of a choice, as a browser does, though to it these events are not the person's.
  const announce = (el) => {
    const { Event } = defaultView(ownerDocument(el));
    el.dispatchEvent(new Event("input", { bubbles: true, composed: true }));
    el.dispatchEvent(new Event("change", { bubbles: true }));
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

  "THE CALLS";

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
