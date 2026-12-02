const snapshot = window[Symbol.for("dbsearcher.snapshot")];
if (!snapshot || snapshot.url !== location.href) throw Error("The catalog page changed during extraction");
const nodes = arguments[0].map(id => {
    const node = snapshot.fragments.get(id);
    if (!node) throw Error("The model selected an unknown content reference");
    return node;
});
// A nested selection is already included in the selected ancestor.
return nodes.filter((node, i) => nodes.indexOf(node) === i &&
    !nodes.some(other => other !== node && other.contains(node)))
    .map(node => node.outerHTML).join("\n");
