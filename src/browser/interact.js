// Actions can address only nodes from the most recent browser observation.
(action, expectedUrl, credentials) => {
    const snapshot = globalThis.dbObservation;
    if (!snapshot || location.href !== expectedUrl || snapshot.url !== expectedUrl)
        throw Error("The browser page changed. Observe it again.");
    function node(id) {
        const element = snapshot.nodes.get(id);
        if (!element?.isConnected || element.disabled) throw Error("This control is stale or disabled");
        return element;
    }
    function fill(element, value) {
        if (element.isContentEditable) element.textContent = value;
        else {
            const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(element), "value")?.set;
            if (!setter) throw Error("Select an editable control");
            setter.call(element, value);
        }
        element.dispatchEvent(new Event("input", {bubbles:true, composed:true}));
        element.dispatchEvent(new Event("change", {bubbles:true}));
    }
    function click(element) {
        const anchor = element.closest("a[href]");
        if (anchor && (anchor.origin !== location.origin || !["","_self"].includes(anchor.target)))
            throw Error("Use a same-origin link in the queue");
        element.scrollIntoView({block:"center"});
        element.click();
    }
    switch (action.type) {
        case "click": click(node(action.id)); break;
        case "fill": {
            const element = node(action.id);
            if (!element.matches("input:not([type]),input:is([type=text],[type=search],[type=date],[type=number]),textarea,select") && !element.isContentEditable)
                throw Error("Select a search field");
            fill(element, action.value);
            globalThis.dbEditedFields ??= new WeakSet();
            globalThis.dbEditedFields.add(element);
            break;
        }
        case "scroll": {
            const element = action.id ? node(action.id) : document.scrollingElement;
            element.scrollBy(0, element.clientHeight * (action.up ? -0.85 : 0.85));
            break;
        }
        case "login": {
            const username = node(action.username), password = node(action.password), submit = node(action.submit);
            const form = password.form;
            if (!form || username.form !== form || submit.form !== form || password.type !== "password" ||
                !username.matches('input:not([type]),input:is([type=text],[type=email],[type=tel])') ||
                !submit.matches('button:not([type]),button[type=submit],input[type=submit]') ||
                (submit.getAttribute("formmethod") || form.method).toLowerCase() !== "post" ||
                new URL(submit.getAttribute("formaction") || form.action, document.baseURI).origin !== location.origin ||
                !["","_self"].includes(submit.getAttribute("formtarget") || form.target))
                throw Error("Login requires a same-origin POST form");
            fill(username, credentials[0]); fill(password, credentials[1]); click(submit);
            break;
        }
        default: throw Error("Unsupported browser action");
    }
}
