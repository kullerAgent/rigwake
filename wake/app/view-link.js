// View screen in one tap, the wake app's side: a tap on the "View screen" link leaves the time in
// this tab's sessionStorage, and the link goes on as a plain link. The Screen page reads the mark
// as it loads and starts the view by itself (takeViewMark in screen-logic.js). With no mark the
// Screen page of a paired phone comes back here. Nothing else is done here.

/** The mark's name. The Screen page has the same one, VIEW_MARK_KEY in screen-logic.js. */
export const MARK_KEY = 'rigwake.viewScreen';

/**
 * Writes the time `wall` (Date.now()) as the mark. `storageOf` gives the storage: a browser that
 * refuses storage throws as it is asked for. Such a browser can't keep a pairing either.
 */
export function writeMark(storageOf, wall) {
  try {
    storageOf().setItem(MARK_KEY, String(wall));
  } catch {
    // No mark. The link goes on all the same.
  }
}

// Under node there is no page: the tests take the two names above.
if (typeof document !== 'undefined') {
  document.getElementById('viewScreen')?.addEventListener('click', () => {
    writeMark(() => sessionStorage, Date.now());
  });
}
