// Moves an element to the end of the page, so a menu placed with `position: fixed` is placed
// against the window and not against a parent that is being moved or scaled (a section
// fading in is scaled, and a fixed child of a scaled parent goes with it).
export function portal(node) {
  document.body.appendChild(node);
  return {
    destroy() {
      node.remove();
    },
  };
}
