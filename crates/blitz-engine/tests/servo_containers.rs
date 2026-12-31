//! CSS container queries, which Servo itself leaves out, in a real, windowless Servo.
//!
//! Servo starts once per process, so this has a test program of its own. Each case is a page with a
//! script that looks at it once it has loaded, and what that script should find.

use std::fmt::Write as _;
use std::rc::Rc;
use std::thread;
use std::time::{Duration, Instant};

use blitz_core::TabId;
use blitz_engine::servo::{EventLoopWaker, RenderingContext, SoftwareRenderingContext};
use blitz_engine::{
    EngineConfig, EngineEvent, IsolationMode, ServoEngine, ViewportRect, WebEngine, dpi,
};

const TAB: TabId = TabId(1);
const PATIENCE: Duration = Duration::from_secs(30);
const VIEW: ViewportRect = ViewportRect {
    x: 0,
    y: 0,
    width: 1000,
    height: 700,
};
const NARROW: ViewportRect = ViewportRect { width: 600, ..VIEW };

struct Case {
    name: &'static str,
    page: &'static str,
    /// The body of an async function. `frames(n)` waits until the page was drawn that often.
    script: &'static str,
    expected: &'static str,
}

const fn case(
    name: &'static str,
    page: &'static str,
    script: &'static str,
    expected: &'static str,
) -> Case {
    Case {
        name,
        page,
        script,
        expected,
    }
}

const RULES: [Case; 6] = [
    case(
        "scripts can list the rules",
        "<style>@container srp (min-width: 500px) { p { color: red } }</style>",
        "const r = document.styleSheets[0].cssRules[0];
         return [r.type, r.conditionText, r.cssRules.length, r.cssText.startsWith('@container srp')].join('|')",
        "0|srp (min-width: 500px)|1|true",
    ),
    case(
        "scripts can add and remove rules inside",
        "<style>body { margin: 0; container: srp / inline-size } @container srp {}</style><p id=p>",
        "const r = document.styleSheets[0].cssRules[1];
         r.insertRule('p { width: 100px }', 0); const on = p.offsetWidth;
         r.deleteRule(0); return on + '|' + p.offsetWidth",
        "100|1000",
    ),
    case(
        "a name alone is enough",
        "<style>body { container: srp / inline-size } @container srp { p { width: 100px } }</style><p id=p>",
        "return p.offsetWidth",
        "100",
    ),
    case(
        "another name isn't",
        "<style>body { margin: 0; container: srp / inline-size } @container other { p { width: 100px } }</style><p id=p>",
        "return p.offsetWidth",
        "1000",
    ),
    case(
        "the units are known",
        "",
        "return ['cqw', 'cqh', 'cqi', 'cqb', 'cqmin', 'cqmax'].map(u => CSS.supports('width', '10' + u)).join()",
        "true,true,true,true,true,true",
    ),
    case(
        "units without a container go by the window",
        "<style>p { width: 10cqw; height: 10cqh }</style><p id=p>",
        "return p.offsetWidth + '|' + p.offsetHeight",
        "100|70",
    ),
];

const SIZES: [Case; 12] = [
    case(
        "wide enough",
        "<style>body { container: srp / inline-size } @container srp (min-width: 756px) { p { width: 100px } }</style><p id=p>",
        "return p.offsetWidth",
        "100",
    ),
    case(
        "too narrow",
        "<style>body { margin: 0; container: srp / inline-size } @container srp (min-width: 5000px) { p { width: 100px } }</style><p id=p>",
        "return p.offsetWidth",
        "1000",
    ),
    case(
        "the nearest container counts",
        "<style>body, div { margin: 0; container-type: inline-size } div { width: 600px }
         @container (max-width: 700px) { p { width: 100px } }</style><p id=out></p><div><p id=p></div>",
        "return out.offsetWidth + '|' + p.offsetWidth",
        "1000|100",
    ),
    case(
        "conditions can be combined",
        "<style>div { width: 600px; container-type: inline-size }
         @container (width > 500px) and (not (width > 700px)) { p { width: 100px } }
         @container (width < 100px), (width = 600px) { p { height: 30px } }
         @container (min-width: 400px) { @container (max-width: 700px) { p { margin-left: 7px } } }</style><div><p id=p></div>",
        "return [p.offsetWidth, p.offsetHeight, p.offsetLeft - p.parentNode.offsetLeft].join('|')",
        "100|30|7",
    ),
    case(
        "three deep",
        "<style>div { container-type: inline-size } #a { width: 800px }
         @container (width: 800px) { #b { width: 500px } }
         @container (width: 500px) { #c { width: 300px } }
         @container (width: 300px) { p { width: 100px } }</style>
         <div id=a><div id=b><div id=c><p id=p></div></div></div>",
        "return [b.offsetWidth, c.offsetWidth, p.offsetWidth].join('|')",
        "500|300|100",
    ),
    case(
        "units follow the container",
        "<style>div { width: 600px; height: 400px; container-type: size } p { margin: 0; width: 10cqi; height: 10cqb }</style><div><p id=p></div>",
        "return p.offsetWidth + '|' + p.offsetHeight",
        "60|40",
    ),
    case(
        "padding doesn't count",
        "<style>div { width: 600px; padding: 50px; container-type: inline-size } @container (width: 600px) { p { width: 100px } }</style><div><p id=p></div>",
        "return p.offsetWidth",
        "100",
    ),
    case(
        "a size is right as soon as it is asked for",
        "<style>div { width: 600px; container-type: inline-size } p { margin: 0 } @container (width < 400px) { p { width: 100px } }</style><div id=box><p id=p></div>",
        "const seen = [p.offsetWidth]; box.style.width = '300px'; seen.push(p.offsetWidth);
         box.style.width = '500px'; seen.push(p.offsetWidth); return seen.join('|')",
        "600|100|500",
    ),
    case(
        "a positioned container follows by itself",
        "<style>div { position: absolute; width: 600px; container-type: inline-size } p { margin: 0 } @container (width < 400px) { p { width: 100px } }</style><div id=box><p id=p></div>",
        "await frames(2); const seen = [p.offsetWidth]; box.style.width = '300px'; await frames(2);
         seen.push(p.offsetWidth); return seen.join('|')",
        "600|100",
    ),
    case(
        "boxes can appear",
        "<style>div { width: 600px; container-type: inline-size } span { display: none } @container (width < 400px) { span { display: block; height: 9px } }</style><div id=box>text<span id=s>x</span></div>",
        "await frames(2); const seen = [s.offsetHeight]; box.style.width = '300px'; await frames(2);
         seen.push(s.offsetHeight); box.style.width = '600px'; seen.push(s.offsetHeight); return seen.join('|')",
        "0|9|0",
    ),
    case(
        "a flex and a grid item can be containers",
        "<style>main { display: flex; width: 800px } section { display: grid; width: 800px; grid-template-columns: 300px 1fr }
         div { container-type: inline-size; flex: 1 } @container (width: 400px) { #f { width: 100px } } @container (width: 500px) { #g { width: 100px } }</style>
         <main><div><p id=f></div><div></div></main><section><i></i><div><p id=g></div></section>",
        "return f.offsetWidth + '|' + g.offsetWidth",
        "100|100",
    ),
    case(
        "an iframe inside follows",
        "<style>div { width: 600px; container-type: inline-size } iframe { border: 0; width: 500px } @container (width < 400px) { iframe { width: 200px } }</style><div id=box><iframe id=f srcdoc='<p>x'></iframe></div>",
        "await frames(3); const seen = [f.contentWindow.innerWidth]; box.style.width = '300px'; await frames(4);
         seen.push(f.contentWindow.innerWidth); return seen.join('|')",
        "500|200",
    ),
];

const CONTAINMENT: [Case; 9] = [
    case(
        "contents don't widen a container",
        "<style>div { float: left; container-type: inline-size } p { width: 300px; height: 300px; margin: 0 }</style><div id=box><p></div>",
        "return box.offsetWidth + '|' + box.offsetHeight",
        "0|300",
    ),
    case(
        "contents don't heighten a size container",
        "<style>div { container-type: size } p { height: 300px; margin: 0 }</style><div id=box><p></div>",
        "return box.offsetHeight",
        "0",
    ),
    case(
        "the same in a flex row",
        "<style>main { display: flex; align-items: start } div { container-type: size } #w { container-type: inline-size } p { width: 300px; height: 300px; margin: 0 }</style>
         <main><div id=box><p></div><div id=w><p></div></main>",
        "return [box.offsetWidth, box.offsetHeight, w.offsetWidth, w.offsetHeight].join('|')",
        "0|0|0|300",
    ),
    case(
        "the same in a flex column",
        "<style>main { display: flex; flex-direction: column; align-items: start } div { container-type: size } #w { container-type: inline-size } p { width: 300px; height: 300px; margin: 0 }</style>
         <main><div id=box><p></div><div id=w><p></div></main>",
        "return [box.offsetWidth, box.offsetHeight, w.offsetWidth, w.offsetHeight].join('|')",
        "0|0|0|300",
    ),
    case(
        "the same in a grid",
        "<style>main { display: grid; grid-template-columns: auto auto; justify-content: start; align-items: start } div { container-type: size } #w { container-type: inline-size } p { width: 300px; height: 300px; margin: 0 }</style>
         <main><div id=box><p></div><div id=w><p></div></main>",
        "return [box.offsetWidth, box.offsetHeight, w.offsetWidth, w.offsetHeight].join('|')",
        "0|0|0|300",
    ),
    case(
        "a container that is itself a flex box or a grid",
        "<style>main { float: left; container-type: size } #a { display: flex } #b { display: grid } p { width: 300px; height: 300px; margin: 0 }</style>
         <main id=a><p></main><main id=b><p></main>",
        "return [a.offsetWidth, a.offsetHeight, b.offsetWidth, b.offsetHeight].join('|')",
        "0|0|0|0",
    ),
    case(
        "a query can't feed itself",
        "<style>div { float: left; container-type: inline-size; min-width: 50px } p { width: 300px; margin: 0 } @container (width > 200px) { p { width: 10px } }</style><div id=box><p id=p></div>",
        "return box.offsetWidth + '|' + p.offsetWidth",
        "50|300",
    ),
    case(
        "a container stands beside a float",
        "<style>i { float: left; width: 100px; height: 100px } div { container-type: inline-size; height: 10px } body { margin: 0 }</style><i></i><div id=box></div>",
        "return box.offsetLeft + '|' + box.offsetWidth",
        "100|900",
    ),
    case(
        "a script can make a box a container",
        "<style>p { height: 300px; margin: 0 }</style><div id=box><p></div>",
        "const seen = [box.offsetHeight]; box.style.containerType = 'size'; seen.push(box.offsetHeight);
         box.style.containerType = ''; seen.push(box.offsetHeight); return seen.join('|')",
        "300|0|300",
    ),
];

const CHANGES: [Case; 21] = [
    case(
        "nothing slides on first load inside two containers",
        "<style>#a { width: 800px } #a, #b { container-type: inline-size } @container (width: 800px) { #b { width: 500px } }
         p { width: 300px; transition: width 5s } @container (width: 500px) { p { width: 100px } }</style><div id=a><div id=b><p id=p></div></div>",
        "const seen = [p.offsetWidth]; await frames(4); seen.push(p.offsetWidth); return seen.join('|')",
        "100|100",
    ),
    case(
        "new contents don't slide when the container changes along with them",
        "<style>div { width: 600px; container-type: inline-size } p { width: 300px; transition: width 5s } @container (width < 400px) { p { width: 100px } }</style><div id=box></div>",
        "await frames(2); box.innerHTML = '<p id=p></p>'; box.style.width = '300px'; const seen = [p.offsetWidth]; await frames(4); seen.push(p.offsetWidth); return seen.join('|')",
        "100|100",
    ),
    case(
        "old contents slide when their box becomes a container",
        "<style>div { width: 600px } p { width: 300px; transition: width 5s } @container (width: 600px) { p { width: 100px } }</style><div id=box><p id=p></div>",
        "await frames(2); box.style.containerType = 'inline-size'; await frames(4); return p.offsetWidth > 100 && p.offsetWidth < 300",
        "true",
    ),
    case(
        "neighbours that look alike have pseudo-elements of their own",
        "<style>main { display: grid; grid-template-columns: 200px 600px } .card { container-type: inline-size } .card::before { content: ''; display: block; width: 50cqw; height: 10px }
         @container (min-width: 400px) { .card::before { height: 20px } }</style><main><div class=card></div><div class=card></div></main>",
        "return [...document.querySelectorAll('.card')].map(c => getComputedStyle(c, '::before')).map(s => s.width + ' ' + s.height).join('|')",
        "100px 10px|300px 20px",
    ),
    case(
        "a query can switch off an animation",
        "<style>div { width: 600px; container-type: inline-size } @keyframes k { from { height: 50px } to { height: 50px } } p, p::before { content: ''; display: block; height: 10px; animation: k 1s infinite }
         @container (min-width: 400px) { p, p::before { animation: none } }</style><div><p id=p></div>",
        "await frames(4); return p.offsetHeight + '|' + getComputedStyle(p, '::before').height",
        "10|10px",
    ),
    case(
        "a query can switch on an animation",
        "<style>div { width: 600px; container-type: inline-size } @keyframes k { from { height: 50px } to { height: 50px } } p { height: 10px } @container (min-width: 400px) { p { animation: k 1s infinite } }</style><div><p id=p></div>",
        "await frames(4); return p.offsetHeight",
        "50",
    ),
    case(
        "cards that look alike and change together",
        "<style>main { display: grid; grid-template-columns: 200px 600px } .card { container-type: inline-size } p { margin: 0 } .x .card { color: red }
         @container (min-width: 400px) { b { display: block; width: 100px } } @container (max-width: 399px) { b { display: block; width: 50px } }</style>
         <main id=m><div class=card><p><b>x</b></div><div class=card><p><b>x</b></div></main>",
        "const widths = () => [...document.querySelectorAll('b')].map(b => b.offsetWidth).join();
         await frames(2); const seen = [widths()]; m.className = 'x'; seen.push(widths()); return seen.join('|')",
        "50,100|50,100",
    ),
    case(
        "thirty levels that depend on each other",
        "<style>.c { container-type: inline-size } #m { width: 200px }</style><style id=s></style><div id=m class=c></div>",
        "let last = m; for (let w = 200; w > 170; w--) { s.sheet.insertRule(`@container (width = ${w}px) { .c { max-width: ${w - 1}px } }`);
         const next = document.createElement('div'); next.className = 'c'; last.append(next); last = next }
         return last.offsetWidth",
        "170",
    ),
    case(
        "cards that look alike follow their own widths",
        "<style>.card { container-type: inline-size } p { margin: 0 } @container (min-width: 400px) { p { width: 100px } }</style>
         <div style='width: 200px'><div class=card><p><b>x</b></div></div><div style='width: 600px'><div class=card><p><b>x</b></div></div>",
        "return [...document.querySelectorAll('p')].map(p => p.offsetWidth).join('|')",
        "200|100",
    ),
    case(
        "forty cards too, also after a change",
        "<style>.card { container-type: inline-size } b { display: block } @container (min-width: 400px) { b { width: 100px } }</style><main id=m></main>",
        "for (let i = 0; i < 40; i++) m.insertAdjacentHTML('beforeend', `<div style='width:${i % 2 ? 600 : 200}px'><div class=card><p><b>x</b></p></div></div>`);
         const wrong = () => [...m.children].filter(c => c.querySelector('b').offsetWidth !== (c.offsetWidth === 600 ? 100 : 200)).length;
         const seen = [wrong()]; [...m.children].forEach((c, i) => c.style.width = i % 2 ? '200px' : '600px');
         seen.push(wrong()); return seen.join('|')",
        "0|0",
    ),
    case(
        "nothing slides into place on first load",
        "<style>div { width: 600px; container-type: inline-size } p { width: 300px; transition: width 5s } @container (width: 600px) { p { width: 100px } }</style><div><p id=p></div>",
        "const seen = [p.offsetWidth]; await frames(4); seen.push(p.offsetWidth); return seen.join('|')",
        "100|100",
    ),
    case(
        "a later change does slide",
        "<style>div { width: 600px; container-type: inline-size } p { width: 300px; transition: width 5s } @container (width: 600px) { p { width: 100px } }</style><div id=box><p id=p></div>",
        "await frames(2); box.style.width = '500px'; await frames(4); return p.offsetWidth >= 100 && p.offsetWidth < 250",
        "true",
    ),
    case(
        "hidden and shown again",
        "<style>div { width: 600px; container-type: inline-size } @container (width: 600px) { p { width: 100px } } @container (width: 500px) { p { width: 50px } }</style><div id=box><p id=p></div>",
        "await frames(2); const seen = [p.offsetWidth]; box.style.display = 'none'; seen.push(p.offsetWidth); await frames(2);
         box.style.width = '500px'; box.style.display = ''; seen.push(p.offsetWidth); return seen.join('|')",
        "100|0|50",
    ),
    case(
        "no longer a container",
        "<style>body { margin: 0 } div { width: 600px; container-type: inline-size } p { margin: 0 } @container (width: 600px) { p { width: 100px } }</style><div id=box><p id=p></div>",
        "const seen = [p.offsetWidth]; box.style.containerType = 'normal'; seen.push(p.offsetWidth);
         box.style.containerType = ''; seen.push(p.offsetWidth); box.style.display = 'contents'; seen.push(p.offsetWidth); return seen.join('|')",
        "100|600|100|1000",
    ),
    case(
        "taken out and moved to another container",
        "<style>div { width: 600px; container-type: inline-size } #two { width: 300px } p { margin: 0 } @container (width: 600px) { p { width: 100px } }</style><div id=one><p id=p></div><div id=two></div>",
        "const seen = [p.offsetWidth]; const first = one; two.append(p); seen.push(p.offsetWidth); first.remove(); two.before(first); first.append(p);
         seen.push(p.offsetWidth); return seen.join('|')",
        "100|300|100",
    ),
    case(
        "pseudo-elements",
        "<style>div { width: 600px; container-type: inline-size } div::before, p::before { content: ''; display: block; width: 7px } @container (width: 600px) { div::before, p::before { width: 10cqw } }</style><div id=box><p id=p></div>",
        "return [box, p].map(e => getComputedStyle(e, '::before').width).join('|')",
        "60px|60px",
    ),
    case(
        "added later",
        "<style>div { width: 600px; container-type: inline-size } @container (width: 600px) { p { width: 100px } }</style><div id=box></div>",
        "await frames(2); box.innerHTML = '<section><p id=p></p></section>'; return p.offsetWidth",
        "100",
    ),
    case(
        "text and boxes change along with the query",
        "<style>div { width: 600px; container-type: inline-size } @container (width < 500px) { p { display: inline } b { display: grid } }</style><div id=box>one<p id=p>two <b>three</b></p></div>",
        "for (let i = 0; i < 6; i++) { box.append('text', document.createElement('b')); box.firstChild.data += 'x'; box.style.width = (i % 2 ? 600 : 400) + 'px'; if (i % 3) await frames(1); }
         return getComputedStyle(p).display",
        "block",
    ),
    case(
        "a custom element's insides follow its outer container",
        "<style>div { width: 600px; container-type: inline-size }</style><div id=box><section id=s></section></div>",
        "s.attachShadow({ mode: 'open' }).innerHTML = '<style>@container (width < 400px) { p { width: 100px } } p { margin: 0 }</style><p></p>';
         const p = s.shadowRoot.querySelector('p'); const seen = [p.offsetWidth]; box.style.width = '300px'; seen.push(p.offsetWidth); return seen.join('|')",
        "600|100",
    ),
    case(
        "a running animation goes on",
        "<style>@keyframes k { from { height: 100px } to { height: 200px } } div { width: 600px; container-type: inline-size } p { animation: k 100s linear -50s } @container (width < 400px) { p { width: 100px } }</style><div id=box><p id=p></div>",
        "await frames(3); box.style.width = '300px'; await frames(3); const h = p.offsetHeight; return p.offsetWidth + '|' + (h > 140 && h < 160)",
        "100|true",
    ),
    case(
        "a deep nest settles",
        "<style>div { container-type: inline-size; padding: 0 5px } @container (width > 700px) { i { display: block; width: 50cqw } }</style><main id=m></main>",
        "m.innerHTML = '<div>'.repeat(20) + '<i id=i></i>'; m.style.width = '1000px'; return i.offsetWidth",
        "400",
    ),
];

/// Random nested pages that a script changes, compared with a fresh copy of the same page. If a
/// change left something behind, a box is elsewhere in the copy.
const RANDOM_PAGES: Case = case(
    "random pages look like fresh copies of themselves",
    "<style>body { margin: 0 }
     @container (width > 200px) { div { border-left: 3px solid; margin-top: 2px } }
     @container (width < 150px) { div { padding-top: 4px } }
     @container (width > 280px) { div > div:nth-child(2) { display: flex !important } }
     @container (height > 30px) { div { min-height: 3cqh; text-indent: 2cqw } }</style>",
    "let seed = 7919;
     const random = n => { seed = (seed * 1103515245 + 12345) % 2147483648; return Math.floor(seed / 65536) % n };
     const pick = list => list[random(list.length)];
     const look = () => Object.entries({
         display: ['block', 'block', 'flex', 'grid', 'inline-block', 'inline'],
         'container-type': ['normal', 'normal', 'inline-size', 'inline-size', 'size'],
         width: ['auto', 'auto', '50%', '120px', '300px'],
         height: ['auto', 'auto', '40px'],
         float: ['none', 'none', 'none', 'left'],
         position: ['static', 'static', 'static', 'relative', 'absolute'],
     }).map(([name, values]) => name + ':' + pick(values)).join(';');
     const make = depth => {
         const box = document.createElement('div');
         box.style.cssText = look();
         const children = depth ? 1 + random(3) : 0;
         for (let i = 0; i < children; i++) { if (!random(3)) box.append('some text '); box.append(make(depth - 1)) }
         if (!children) box.append('leaf');
         return box;
     };
     const boxes = page => [...page.querySelectorAll('*')].map(box => {
         const { left, top, width, height } = box.getBoundingClientRect();
         return [left, top, width, height].map(side => side.toFixed(1)).join();
     });
     let same = 0, matched = 0;
     for (let i = 0; i < 40; i++) {
         const page = document.createElement('main');
         page.style.cssText = 'width: 600px; display: flow-root';
         page.append(make(4)); document.body.append(page); page.offsetWidth;
         for (let j = 0; j < 5; j++) {
             const box = pick([...page.querySelectorAll('div')]);
             [() => box.style.cssText = look(), () => page.style.width = pick(['600px', '350px', '200px']),
              () => box.append(make(1)), () => box.style.width = pick(['80px', '250px', 'auto'])][random(4)]();
             const changed = boxes(page).join(' ');
             matched += [...page.querySelectorAll('div')].some(box => getComputedStyle(box).borderLeftWidth === '3px');
             if (!random(3)) await frames(1);
             const copy = page.cloneNode(true);
             page.style.display = 'none'; page.after(copy);
             same += boxes(copy).join(' ') === changed;
             copy.remove(); page.style.display = 'flow-root';
         }
         page.remove();
     }
     return same + ' of 200 the same, queries matched: ' + (matched > 100)",
    "200 of 200 the same, queries matched: true",
);

struct NoWaker;

impl EventLoopWaker for NoWaker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(Self)
    }

    fn wake(&self) {}
}

/// The address of a page that puts what its script finds into its title, after a `=`.
fn address(page: &str, script: &str) -> String {
    let page = format!(
        "<!doctype html>{page}<script>
        const frames = async n => {{ while (n--) await new Promise(requestAnimationFrame) }};
        addEventListener('load', async () => {{
            let found;
            try {{ found = await (async () => {{ {script} }})() }} catch (e) {{ found = 'error: ' + e }}
            document.title = '=' + found;
        }})</script>"
    );
    let page = page
        .replace('%', "%25")
        .replace('#', "%23")
        .replace('\n', " ");
    format!("data:text/html,{page}")
}

/// Wait for the title to hold an answer.
fn answer(engine: &mut ServoEngine) -> String {
    let started = Instant::now();
    while started.elapsed() < PATIENCE {
        engine.spin_event_loop();
        let _ = engine.paint_active();
        for event in engine.drain_events() {
            if let EngineEvent::TitleChanged { title, .. } = event
                && let Some(found) = title.strip_prefix('=')
            {
                return found.to_string();
            }
        }
        thread::sleep(Duration::from_millis(2));
    }
    "no answer".to_string()
}

#[test]
#[ignore = "starts Servo"]
fn boxes_follow_their_containers() {
    let size = dpi::PhysicalSize::new(VIEW.width, VIEW.height);
    let context: Rc<dyn RenderingContext> =
        Rc::new(SoftwareRenderingContext::new(size).expect("a software renderer"));
    let config = EngineConfig {
        isolation: IsolationMode::SingleProcess,
        enable_sandbox: false,
        https_first: false,
        http_disk_cache_path: None,
    };
    let mut engine = ServoEngine::headless(config, Rc::clone(&context), Box::new(NoWaker));
    let mut wrong = String::new();
    let mut check = |name: &str, found: &str, expected: &str| {
        println!(
            "{} {name}: {found}",
            if found == expected { "ok " } else { "BAD" }
        );
        if found != expected {
            let _ = writeln!(wrong, "{name}: {found}, not {expected}");
        }
    };

    for case in RULES
        .iter()
        .chain(&SIZES)
        .chain(&CONTAINMENT)
        .chain(&CHANGES)
        .chain([&RANDOM_PAGES])
    {
        engine
            .create_webview(TAB, &address(case.page, case.script), VIEW)
            .expect("a web view");
        check(case.name, &answer(&mut engine), case.expected);
        engine.destroy_webview(TAB);
    }

    let page = "<style>body { margin: 0; container-type: inline-size } @container (width < 700px) { p { width: 100px } }</style><p id=p>";
    let script = "onresize = () => document.title = '=' + p.offsetWidth; return p.offsetWidth";
    engine
        .create_webview(TAB, &address(page, script), VIEW)
        .expect("a web view");
    check("a wide window", &answer(&mut engine), "1000");
    engine.resize(TAB, NARROW).expect("another size");
    // Resizing can leave an error behind, at which debug builds of Servo stop.
    let _ = context.gleam_gl_api().get_error();
    check("the same window, narrower", &answer(&mut engine), "100");

    assert!(wrong.is_empty(), "\n{wrong}");
}
