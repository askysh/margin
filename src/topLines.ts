// The lines above a meeting: a question, a part that was not recorded, where it came from
// (DECISIONS.md D129). Each came with its own part of Margin, and together they push the
// meeting off the page. So at most two show, in the order of what the user must do.

export const TOP_LINES = 2;

/** A finished meeting, from the line that needs the user most. */
const FINISHED = ["finishing", "no-speech", "question", "audio", "origin"] as const;
/** While a recording runs, a side that is lost comes first. */
const LIVE = ["alert", "question", "capture", "rolling"] as const;

export type TopLine = (typeof FINISHED)[number] | (typeof LIVE)[number];

/** The lines that show, and how many wait. `every` is after a click on the rest. */
export function topLines(there: Partial<Record<TopLine, boolean>>, live = false, every = false): { shown: TopLine[]; more: number } {
  const order: readonly TopLine[] = live ? LIVE : FINISHED;
  const all = order.filter((line) => there[line]);
  const shown = every ? all : all.slice(0, TOP_LINES);
  return { shown, more: all.length - shown.length };
}
