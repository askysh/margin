// The keys of the recording player (DECISIONS.md D127): Space plays and pauses, and Left and
// Right go 10 seconds. They work wherever the focus is, but never take a key from a text
// field, a menu, a dialog, or a control that the keyboard is on.

export type PlayerKey = "toggle" | "back" | "forward";

export const SKIP_SECS = 10;
export const SPEEDS = [1, 1.25, 1.5, 2] as const;

/** What the key press is, and what has the focus. */
export interface KeyPress {
  key: string;
  modified: boolean;
  repeat: boolean;
  /** The focused element's tag, in lower case. "body" when nothing has the focus. */
  tag: string;
  /** The `type` of an input. */
  type: string;
  editable: boolean;
  /** The keyboard put the focus there (`:focus-visible`). A click did not. */
  byKeyboard: boolean;
  /** It is in a menu, a dialog or a popover. */
  inPopup: boolean;
}

export function playerKey(press: KeyPress): PlayerKey | null {
  const action = press.key === " " ? "toggle" : press.key === "ArrowLeft" ? "back" : press.key === "ArrowRight" ? "forward" : null;
  if (!action || press.modified || press.editable || press.inPopup) return null;
  // Holding Space must not start and stop without end. Holding an arrow keeps going.
  if (action === "toggle" && press.repeat) return null;
  if (press.tag === "textarea" || press.tag === "select") return null;
  if (press.tag === "input") {
    // The position slider of the player: Space plays, and the arrows go 10 seconds.
    return press.type === "range" ? action : null;
  }
  // Space presses the button or link that the keyboard is on.
  if (action === "toggle" && press.byKeyboard && press.tag !== "body") return null;
  return action;
}

export function nextSpeed(now: number): number {
  const i = SPEEDS.indexOf(now as (typeof SPEEDS)[number]);
  return SPEEDS[(i + 1) % SPEEDS.length];
}

/** The stored speed, or 1 for anything that is not one of the choices. */
export function storedSpeed(text: string | null): number {
  const n = Number(text);
  return (SPEEDS as readonly number[]).includes(n) ? n : 1;
}
