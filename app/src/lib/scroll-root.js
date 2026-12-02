// The box a page scrolls in, for an IntersectionObserver's `root`. With no root the observer
// measures against the window, and a scrolling panel in between clips what it sees without
// the observer's margin: "load when within 400px" then only fires once the thing is on
// screen. Measured against the panel itself, the margin works.

/** The nearest ancestor of `node` that scrolls up and down, or null (the window). */
export function scrollRoot(node) {
  for (let el = node?.parentElement; el && el !== document.body && el !== document.documentElement; el = el.parentElement) {
    const { overflowY } = getComputedStyle(el);
    if (overflowY === 'auto' || overflowY === 'scroll' || overflowY === 'overlay') return el;
  }
  return null;
}
