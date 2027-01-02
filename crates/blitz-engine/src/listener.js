// WebView2 keeps scripts waiting while a page is on its way, also while Blitz holds that page. Messages
// still arrive, so this runs in every page before its own scripts and answers them with the page script.
(() => {
  const host = window.chrome.webview;
  if (!host) return;
  const post = host.postMessage.bind(host);
  // The page has the keyboard itself, so only it can tell Blitz that someone types.
  const sign = "THE SIGN";
  const call = Reflect.apply;
  const keyOf = Object.getOwnPropertyDescriptor(KeyboardEvent.prototype, "key").get;
  const silent = { __proto__: null, Shift: 1, Control: 1, Alt: 1, AltGraph: 1, Meta: 1, CapsLock: 1, NumLock: 1, Fn: 1 };
  addEventListener("keydown", (event) => {
    if (event.isTrusted && !silent[call(keyOf, event, [])]) post(sign);
  }, true);
  if (top !== self) return;
  const ask = "THE SCRIPT";
  const frame = requestAnimationFrame.bind(window);
  // Strings only, as the page can spoil how anything else is packed.
  const reply = (id, answer) => post(id + " " + (typeof answer === "string" ? answer : "!"));
  host.addEventListener("message", (event) => {
    event.stopImmediatePropagation();
    const asked = event.data;
    const id = asked.id;
    // Chromium drops all clicks and keys until a page has been painted for the first time.
    if (asked.call === "painted") {
      frame(() => frame(() => reply(id, "{}")));
      return;
    }
    let answer = null;
    try {
      answer = ask(asked.call, asked.argument);
    } catch {}
    reply(id, answer);
  });
})();
