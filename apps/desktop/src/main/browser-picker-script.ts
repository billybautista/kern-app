/**
 * Script run inside the page of the embedded browser to let the user point at
 * one element. It resolves with a description of the element, or `null` when
 * the user presses Escape or the pick is cancelled. It is plain JavaScript in a
 * string because it runs in the page, not here; it never leaves anything behind.
 */
export const PICK_ELEMENT_SCRIPT = `(() => {
  if (window.__kernPick) { window.__kernPick.cancel(); }
  const MAX_HTML = 4000;
  const MAX_TEXT = 200;
  const STYLE_PROPERTIES = [
    "display", "position", "width", "height", "margin", "padding", "color",
    "backgroundColor", "fontFamily", "fontSize", "fontWeight", "lineHeight",
    "border", "borderRadius", "opacity", "zIndex"
  ];
  const escapeIdent = (value) =>
    (window.CSS && window.CSS.escape) ? window.CSS.escape(value) : value.replace(/[^a-zA-Z0-9_-]/g, "\\\\$&");

  function isUnique(selector, element) {
    try {
      const found = document.querySelectorAll(selector);
      return found.length === 1 && found[0] === element;
    } catch (_error) { return false; }
  }

  function partFor(element) {
    const tag = element.tagName.toLowerCase();
    for (const attribute of ["data-testid", "data-test", "aria-label", "name"]) {
      const value = element.getAttribute(attribute);
      if (value) { return tag + "[" + attribute + '="' + value.replace(/"/g, '\\\\"') + '"]'; }
    }
    const classes = Array.from(element.classList).slice(0, 2).map((name) => "." + escapeIdent(name)).join("");
    const parent = element.parentElement;
    let part = tag + classes;
    if (parent) {
      const same = Array.from(parent.children).filter((child) => child.tagName === element.tagName);
      if (same.length > 1) { part += ":nth-of-type(" + (same.indexOf(element) + 1) + ")"; }
    }
    return part;
  }

  function selectorFor(element) {
    if (element.id) {
      const byId = "#" + escapeIdent(element.id);
      if (isUnique(byId, element)) { return byId; }
    }
    const parts = [];
    let node = element;
    while (node && node.nodeType === 1 && node !== document.documentElement) {
      parts.unshift(partFor(node));
      const candidate = parts.join(" > ");
      if (isUnique(candidate, element)) { return candidate; }
      node = node.parentElement;
    }
    return parts.join(" > ");
  }

  // What the user typed or the page keeps in scripts is not part of the capture.
  function safeHtml(element) {
    const copy = element.cloneNode(true);
    const scrub = (node) => {
      if (node.nodeType !== 1) { return; }
      const tag = node.tagName.toLowerCase();
      if (tag === "script" || tag === "noscript") { node.textContent = ""; }
      if (tag === "input" || tag === "textarea" || tag === "select") {
        node.removeAttribute("value");
        if (tag === "textarea") { node.textContent = ""; }
      }
      for (const attribute of Array.from(node.attributes)) {
        if (/^on/i.test(attribute.name)) { node.removeAttribute(attribute.name); }
      }
    };
    scrub(copy);
    copy.querySelectorAll("*").forEach(scrub);
    const html = copy.outerHTML;
    return html.length > MAX_HTML ? html.slice(0, MAX_HTML) + "…" : html;
  }

  function describe(element) {
    const computed = window.getComputedStyle(element);
    const styles = {};
    for (const property of STYLE_PROPERTIES) { styles[property] = computed[property] || ""; }
    const box = element.getBoundingClientRect();
    const type = (element.getAttribute("type") || "").toLowerCase();
    const text = type === "password" ? "" : (element.textContent || "").trim().replace(/\\s+/g, " ").slice(0, MAX_TEXT);
    return {
      selector: selectorFor(element),
      tag: element.tagName.toLowerCase(),
      text,
      html: safeHtml(element),
      styles,
      rect: { x: box.x, y: box.y, width: box.width, height: box.height },
      pageUrl: window.location.href
    };
  }

  const outline = document.createElement("div");
  outline.setAttribute("data-kern-pick", "");
  outline.style.cssText = "position:fixed;pointer-events:none;z-index:2147483647;border:2px solid #6d5efc;background:rgba(109,94,252,.15);border-radius:2px;display:none;";
  document.documentElement.appendChild(outline);
  const previousCursor = document.documentElement.style.cursor;
  document.documentElement.style.cursor = "crosshair";

  return new Promise((resolve) => {
    const swallow = (event) => { event.preventDefault(); event.stopPropagation(); event.stopImmediatePropagation(); };
    const move = (event) => {
      const target = event.target;
      if (!target || target === outline || !target.getBoundingClientRect) { return; }
      const box = target.getBoundingClientRect();
      outline.style.display = "block";
      outline.style.left = box.left + "px";
      outline.style.top = box.top + "px";
      outline.style.width = box.width + "px";
      outline.style.height = box.height + "px";
    };
    const events = ["mousedown", "mouseup", "pointerdown", "pointerup", "contextmenu"];
    function finish(element) {
      document.removeEventListener("mousemove", move, true);
      document.removeEventListener("click", click, true);
      document.removeEventListener("keydown", key, true);
      for (const name of events) { document.removeEventListener(name, swallow, true); }
      outline.remove();
      document.documentElement.style.cursor = previousCursor;
      delete window.__kernPick;
      resolve(element ? describe(element) : null);
    }
    function click(event) { swallow(event); finish(event.target === outline ? null : event.target); }
    function key(event) { if (event.key === "Escape") { swallow(event); finish(null); } }
    document.addEventListener("mousemove", move, true);
    document.addEventListener("click", click, true);
    document.addEventListener("keydown", key, true);
    for (const name of events) { document.addEventListener(name, swallow, true); }
    window.__kernPick = { cancel: () => finish(null) };
  });
})()`;

export const CANCEL_PICK_SCRIPT =
  "(() => { if (window.__kernPick) { window.__kernPick.cancel(); } })()";
