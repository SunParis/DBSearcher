// Build a compact, inert projection. Live handles stay in the isolated world.
async (expectedOrigin) => {
    if (location.origin !== expectedOrigin) throw Error("Page is outside the catalog origin");
    await new Promise(resolve => {
        let idle;
        const done = () => { observer.disconnect(); clearTimeout(idle); clearTimeout(deadline); resolve(); };
        const reset = () => { clearTimeout(idle); idle = setTimeout(done, 500); };
        const observer = new MutationObserver(reset);
        observer.observe(document, { childList: true, subtree: true, characterData: true });
        const deadline = setTimeout(done, 3000);
        reset();
    });
    if (!document.body) throw Error("The page has no body yet");
    const nodes = new Map();
    const inert = document.implementation.createHTMLDocument(document.title);
    const attrs = ["role", "aria-label", "title", "alt", "datetime", "name", "type", "placeholder"];
    function project(node, parent) {
        if (node.nodeType === Node.TEXT_NODE) {
            parent.append(node.textContent);
            return;
        }
        if (!(node instanceof Element) || node.matches("script,style,noscript,template,iframe,object,svg,link,meta,input[type=hidden]")) return;
        const style = getComputedStyle(node);
        if (node.hidden || style.display === "none" || style.visibility === "hidden") return;
        const tag = node.localName;
        const children = node instanceof HTMLSlotElement ? node.assignedNodes({flatten:true}) : [];
        const contents = children.length ? children : (node.shadowRoot || node).childNodes;
        const interactive = node.matches("button,a,input,textarea,select,option,[role],[tabindex],[onclick],[contenteditable=true]") || style.cursor === "pointer";
        // Unlabelled layout wrappers add little to the model's view of a large app.
        if (!interactive && (tag === "div" || tag === "span" || tag.includes("-")) &&
                !node.hasAttribute("aria-label") && [...contents].every(n => n.nodeType !== Node.TEXT_NODE || !n.textContent.trim())) {
            for (const child of contents) project(child, parent);
            return;
        }
        const copy = inert.createElement(tag.includes("-") ? "div" : tag);
        const ref = nodes.size + 1;
        nodes.set(ref, node);
        copy.setAttribute("data-db-ref", ref);
        for (const attr of attrs) if (node.hasAttribute(attr)) copy.setAttribute(attr, node.getAttribute(attr));
        if (globalThis.dbEditedFields?.has(node))
            copy.setAttribute("data-db-value", node.isContentEditable ? node.textContent : node.value);
        if (interactive) copy.setAttribute("data-db-control", "true");
        if (node.disabled) copy.setAttribute("disabled", "");
        if (node.checked) copy.setAttribute("checked", "");
        if (tag === "option") {
            copy.value = node.value;
            if (node.selected) copy.setAttribute("selected", "");
        }
        if (tag === "a" && node.hasAttribute("href")) {
            copy.setAttribute("href", node.href);
            if (node.hasAttribute("download")) copy.setAttribute("download", node.download);
        }
        if (node.isContentEditable && !node.parentElement?.isContentEditable) copy.setAttribute("role", "textbox");
        parent.append(copy);
        for (const child of contents) project(child, copy);
    }
    for (const node of document.body.childNodes) project(node, inert.body);
    globalThis.dbObservation = { nodes, url: location.href };
    return { url: location.href, html: inert.documentElement.outerHTML };
}
