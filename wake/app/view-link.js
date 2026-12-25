// View screen in one tap, the wake app's side: a tap on the "View screen" link leaves the time in
// this tab's sessionStorage, and the link goes on as a plain link. The Screen page reads the mark
// as it loads and starts the view by itself (takeViewMark in screen-logic.js). With no mark, or
// with this file not loaded, the Screen page shows its card. Nothing else is done here.

/** The mark's name. The Screen page has the same one, VIEW_MARK_KEY in screen-logic.js. */
export const MARK_KEY = 'rigwake.viewScreen';

/**
 * Writes the time `wall` (Date.now()) as the mark. `storageOf` gives the storage: a browser that
 * refuses storage throws as it is asked for. A refusal changes nothing: the card shows then.
 */
export function writeMark(storageOf, wall) {
  try {
    storageOf().setItem(MARK_KEY, String(wall));
  } catch {
    // No mark, so the Screen page shows its card.
  }
}

// Under node there is no page: the tests take the two names above.
if (typeof document !== 'undefined') {
  document.getElementById('viewScreen')?.addEventListener('click', () => {
    writeMark(() => sessionStorage, Date.now());
  });
}
