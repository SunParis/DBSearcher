// Only locally defined operations can use a reference from the last observation.
const [action, expectedUrl, credentials] = arguments;
const snapshot = window[Symbol.for("dbsearcher.snapshot")];
if (!snapshot || location.href !== expectedUrl || snapshot.url !== expectedUrl) {
    throw Error("The catalog page changed before the action");
}
function element(id) {
    const node = snapshot.elements.get(id);
    if (!node?.isConnected || node.disabled) throw Error("Unavailable element reference " + id);
    return node;
}
function checkTarget(url) {
    if (new URL(url, document.baseURI).origin !== location.origin) {
        throw Error("The action leads outside the catalog origin");
    }
}
function checkForm(form, submit) {
    if (!form) return;
    checkTarget(submit?.getAttribute("formaction") ?? form.action);
    const target = submit?.getAttribute("formtarget") ?? form.target;
    if (target && target !== "_self") throw Error("The form opens another browsing context");
}
function fill(node, value) {
    // Use the native setter so controlled inputs also observe the change event.
    const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(node), "value")?.set;
    if (!setter) throw Error("The referenced field cannot be filled");
    setter.call(node, value);
    node.dispatchEvent(new Event("input", { bubbles: true }));
    node.dispatchEvent(new Event("change", { bubbles: true }));
}
function click(node) {
    if (node.matches("a[href]")) {
        checkTarget(node.href);
        if (!["", "_self"].includes(node.target)) throw Error("Queue the link by reference instead");
    }
    if (typeof node.click !== "function") throw Error("The selected element is not clickable");
    checkForm(node.form, node);
    node.click();
}
if (action.type === "click") {
    click(element(action.id));
} else if (action.type === "login") {
    const user = element(action.username);
    const password = element(action.password);
    const submit = element(action.submit);
    const form = password.form;
    if (!user.matches('input[type=email],input[type=text],input:not([type]),input[type=tel]') ||
        !password.matches('input[type=password]') || !form || user.form !== form ||
        submit.form !== form || !submit.matches('button:not([type]),button[type=submit],input[type=submit]')) {
        throw Error("Login requires a username, a password and a submit button in the same form");
    }
    checkForm(form, submit);
    if ((submit.getAttribute("formmethod") || form.method).toLowerCase() !== "post") {
        throw Error("Login requires a POST form");
    }
    fill(user, credentials[0]);
    fill(password, credentials[1]);
    checkForm(form, submit);
    submit.click();
} else if (action.type === "search") {
    const submit = action.submit == null ? null : element(action.submit);
    const fields = action.fields.map(field => [element(field.id), field.value]);
    if (submit) checkForm(submit.form, submit);
    for (const [node] of fields) {
        if (!node.matches('select,textarea,input:not([type]),input:is([type=text],[type=search],[type=date],[type=number],[type=month],[type=datetime-local])')) {
            throw Error("The referenced element is not a search field");
        }
        checkForm(node.form, submit);
    }
    for (const [node, value] of fields) {
        if (node.matches("select") && !Array.from(node.options).some(option => option.value === value)) {
            throw Error("The selected option does not exist");
        }
        fill(node, value);
    }
    if (submit) click(submit);
    else if (action.enter) {
        const form = fields[0]?.[0].form;
        if (!form) throw Error("Submitting without a button requires a search form");
        checkForm(form, null);
        form.requestSubmit();
    }
} else {
    throw Error("Unknown browser action");
}
return null;
