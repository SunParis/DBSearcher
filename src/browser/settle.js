// Wait for late rendering while allowing pages with continuous updates to settle.
const done = arguments[arguments.length - 1];
let idle;
const finish = () => {
    observer.disconnect();
    clearTimeout(idle);
    clearTimeout(deadline);
    done(null);
};
const reset = () => {
    clearTimeout(idle);
    idle = setTimeout(finish, 350);
};
const observer = new MutationObserver(reset);
observer.observe(document, { childList: true, attributes: true, characterData: true, subtree: true });
const deadline = setTimeout(finish, 3500);
reset();
