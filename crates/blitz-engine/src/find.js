((query, step, limit) => {
    // Runs in the page, so the page can see the text that is looked for and can lie about the
    // answer. Shows a match by selecting it, which costs no layout and leaves no elements behind.
    const selection = getSelection();
    if (!selection) return [0, 0];
    if (!query.trim()) {
        selection.removeAllRanges();
        return [0, 0];
    }
    const literal = query.replace(/[\\^$.*+?()[\]{}|\/]/g, "\\$&").replace(/\s+/g, "\\s+");
    const pattern = new RegExp(literal, "giu");
    const skipped = new Set(["script", "style", "noscript", "template", "textarea", "select",
        "iframe", "object", "video", "audio", "canvas"]);
    // Text runs on through these. All other elements end it, so no match reaches across cells or
    // paragraphs.
    const inline = new Set(["a", "abbr", "b", "bdi", "bdo", "cite", "code", "data", "del", "dfn",
        "em", "font", "i", "ins", "kbd", "mark", "q", "s", "samp", "small", "span", "strong",
        "sub", "sup", "time", "u", "var", "wbr"]);

    // Every match as [first node, offset in it, last node, offset in it].
    const matches = [];
    let text = "";
    let parts = [];
    const search = () => {
        for (const match of text.matchAll(pattern)) {
            if (matches.length >= limit) break;
            const end = match.index + match[0].length;
            const first = parts.findLast(([start]) => start <= match.index);
            const last = parts.findLast(([start]) => start < end);
            const parent = first[1].parentElement;
            const shown = parent.getClientRects().length
                && getComputedStyle(parent).visibility === "visible";
            if (shown) matches.push([first[1], match.index - first[0], last[1], end - last[0]]);
        }
        text = "";
        parts = [];
    };
    const read = (parent) => {
        for (let node = parent.firstChild; node; node = node.nextSibling) {
            if (matches.length >= limit) return;
            if (node.nodeType === Node.TEXT_NODE || node.nodeType === Node.CDATA_SECTION_NODE) {
                if (!node.length) continue;
                parts.push([text.length, node]);
                text += node.data;
            } else if (node.nodeType === Node.ELEMENT_NODE && !skipped.has(node.localName)) {
                const block = !inline.has(node.localName);
                if (block) search();
                read(node);
                if (block) search();
            }
        }
    };
    const root = document.body ?? document.documentElement;
    if (root) read(root);
    search();
    if (!matches.length) {
        selection.removeAllRanges();
        return [0, 0];
    }

    // Go on from the selection, which is the last match or where someone clicked.
    const here = selection.rangeCount ? selection.getRangeAt(0) : null;
    const range = document.createRange();
    const order = ([first, from]) => {
        range.setStart(first, from);
        range.collapse(true);
        return range.compareBoundaryPoints(Range.START_TO_START, here);
    };
    // Servo has no boxes for parts of a text, so guess from how far into its element the match is.
    const top = ([first, from]) => {
        const parent = first.parentElement;
        const box = parent.getBoundingClientRect();
        range.setStart(parent, 0);
        range.setEnd(first, from);
        return box.top + box.height * range.toString().length / parent.textContent.length;
    };
    let index;
    if (here && step === "next") index = matches.findIndex((match) => order(match) > 0);
    else if (here && step === "previous") index = matches.findLastIndex((match) => order(match) < 0);
    else if (here) index = matches.findIndex((match) => order(match) >= 0);
    else index = matches.findIndex((match) => top(match) >= 0);
    if (index < 0) index = here && step === "previous" ? matches.length - 1 : 0;

    const match = matches[index];
    selection.setBaseAndExtent(...match);
    // It can be out of view in a part of the page that scrolls by itself.
    const parent = match[0].parentElement;
    if (parent.getBoundingClientRect().height < innerHeight / 2)
        parent.scrollIntoView({ block: "nearest", inline: "nearest" });
    // The find bar covers the top of the page.
    const y = top(match);
    if (y < 80 || y > innerHeight - 60) scrollBy({ top: y - innerHeight / 2, behavior: "instant" });
    return [index + 1, matches.length];
})
