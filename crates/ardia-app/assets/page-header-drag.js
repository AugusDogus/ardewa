((fx, fy) => {
  const viewport = window.visualViewport;
  if (viewport && (viewport.scale !== 1 || viewport.offsetLeft !== 0 || viewport.offsetTop !== 0)) return null;
  const x = fx * innerWidth;
  const y = fy * innerHeight;
  const element = document.elementFromPoint(x, y);
  const layoutElements = new Set(["HTML", "BODY", "DIV", "HEADER", "NAV", "MAIN", "SECTION", "ARTICLE", "ASIDE", "FOOTER"]);
  if (!element || !layoutElements.has(element.tagName) || document.pointerLockElement) return null;
  const interactive = "a, area, button, input, textarea, select, label, summary, details, dialog, [popover], audio, video, canvas, svg, iframe, object, embed, [role], [tabindex], [draggable], [contenteditable], [aria-controls], [aria-haspopup]";
  for (let ancestor = element; ancestor; ancestor = ancestor.parentElement) {
    if (ancestor.matches(interactive) || ancestor.isContentEditable) return null;
  }
  const style = getComputedStyle(element);
  if (style.cursor !== "auto" && style.cursor !== "default") return null;
  if (style.userSelect === "none") return [element, x, y];
  const range = document.createRange();
  for (const child of element.childNodes) {
    if (child.nodeType !== Node.TEXT_NODE || !child.textContent.trim()) continue;
    range.selectNodeContents(child);
    for (const rect of range.getClientRects()) {
      if (rect.left <= x && x < rect.right && rect.top <= y && y < rect.bottom) return null;
    }
  }
  return [element, x, y];
})(__X__, __Y__)
