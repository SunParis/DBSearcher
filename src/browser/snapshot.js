// Capture both the model's outline and an inert copy for consistent extraction.
if (location.origin !== arguments[0]) throw Error("Catalog navigation left the configured origin");
if (!document.body) throw Error("The catalog has no HTML body");

const elements = new Map();
const fragments = new Map();
const links = {};
const lines = [];
const skip = new Set("script style noscript template meta link head source track".split(" "));
const safe = new Set(("article section main header footer nav aside h1 h2 h3 h4 h5 h6 p div span " +
    "ul ol li dl dt dd table thead tbody tfoot tr th td caption blockquote pre code b strong i em br " +
    "small sup sub time figure figcaption a label").split(" "));
const inert = document.implementation.createHTMLDocument();
const key = Symbol.for("dbsearcher.snapshot");
let serial = 0;

function capture(element, depth) {
    const tag = element.localName;
    if (skip.has(tag) || element.hidden || element.matches("input[type=hidden]")) return null;
    // Option elements can have no box even when their select is visible.
    const style = getComputedStyle(element);
    if (tag !== "option" && (style.display === "none" || style.visibility === "hidden")) return null;
    const id = ++serial;
    const copy = inert.createElement(safe.has(tag) ? tag : "span");
    const notes = {};
    for (const attr of ["name", "type", "role", "aria-label", "placeholder", "alt", "datetime", "title"]) {
        if (element.hasAttribute(attr)) notes[attr] = element.getAttribute(attr);
    }
    if (element.disabled) notes.disabled = true;
    if (tag === "option") {
        notes.value = element.value;
        if (element.selected) notes.selected = true;
    }
    if (element.matches("input[type=submit],input[type=button]")) notes.label = element.value;
    if (element.matches("input[type=checkbox],input[type=radio]")) notes.checked = element.checked;
    if (tag === "form") notes.method = element.method;
    if (tag === "img" && element.alt) copy.textContent = element.alt;
    if (tag === "time" && element.dateTime) copy.setAttribute("datetime", element.dateTime);
    if (tag === "a" && element.hasAttribute("href")) {
        const href = element.getAttribute("href").trim();
        const target = URL.parse(href, document.baseURI);
        if (target && ["http:", "https:"].includes(target.protocol) && !target.username && !target.password) {
            copy.setAttribute("href", target.href);
            if (target.origin === location.origin && href && href !== "#") links[id] = target.href;
            else notes.queueable = false;
            notes.href = target.href;
        } else {
            notes.clickable = true;
            notes.queueable = false;
        }
    }
    elements.set(id, element);
    fragments.set(id, copy);
    const prefix = " ".repeat(depth);
    lines.push(prefix + "#" + id + " " + tag +
        (Object.keys(notes).length ? " " + JSON.stringify(notes) : ""));
    for (const child of element.childNodes) {
        if (child.nodeType === Node.TEXT_NODE) {
            copy.append(child.textContent);
            const text = child.textContent.replace(/\s+/g, " ").trim();
            if (text) lines.push(prefix + " " + text);
        } else if (child.nodeType === Node.ELEMENT_NODE) {
            const node = capture(child, depth + 1);
            if (node) copy.append(node);
        }
    }
    return copy;
}
capture(document.body, 0);
window[key] = { elements, fragments, url: location.href };
return { url: location.href, title: document.title, outline: lines.join("\n"), links };
