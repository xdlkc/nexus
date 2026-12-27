type Browser = Window & { navigation?: { currentEntry?: { index: number } } };

const guards = new WeakMap<Window, () => boolean>();

// Both the settings router and the channel router must consult the editor
// before changing React state, regardless of listener registration order.
export function watchHash(browser: Window, restore: () => void) {
  function changed(event: HashChangeEvent) {
    const guard = guards.get(browser);
    if (guard && !guard()) {
      event.stopImmediatePropagation();
      return;
    }
    restore();
  }
  browser.addEventListener('hashchange', changed);
  return () => browser.removeEventListener('hashchange', changed);
}

export function guardDialogNavigation(browser: Browser, canLeave: () => boolean, close: () => void) {
  const origin = browser.location.href;
  const index = browser.navigation?.currentEntry?.index;
  function release() {
    if (guards.get(browser) === guard) guards.delete(browser);
  }
  function guard() {
    if (browser.location.href === origin) return false;
    if (canLeave()) {
      release();
      close();
      return true;
    }
    // hashchange follows the actual traversal. Undo it without losing
    // forward history, and ignore the return event above.
    const current = browser.navigation?.currentEntry?.index;
    if (index !== undefined && current !== undefined && current !== index) {
      browser.history.go(index - current);
    } else {
      // Older browsers do not expose the traversal direction.
      browser.history.pushState(null, '', origin);
    }
    return false;
  }
  guards.set(browser, guard);
  return release;
}
