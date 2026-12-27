// The size of the text in the main window (DECISIONS.md D126): the window zooms, as a browser
// does, so the page wraps and nothing is cut. prefs.rs has the same list.

export const TEXT_SIZES = [90, 100, 110, 125, 150] as const;

/** The next size in one direction, or the same at the end. */
export function stepSize(now: number, by: 1 | -1): number {
  const at = TEXT_SIZES.indexOf(now as (typeof TEXT_SIZES)[number]);
  const from = at >= 0 ? at : TEXT_SIZES.indexOf(100);
  return TEXT_SIZES[Math.max(0, Math.min(TEXT_SIZES.length - 1, from + by))];
}

/** The size that a key with ⌘ or Ctrl asks for: plus, minus or 0. Null for another key. With
 * Shift, plus is "+" and minus is "_" on a US keyboard. */
export function sizeForKey(key: string, now: number): number | null {
  if (key === "+" || key === "=") return stepSize(now, 1);
  if (key === "-" || key === "_") return stepSize(now, -1);
  if (key === "0") return 100;
  return null;
}
