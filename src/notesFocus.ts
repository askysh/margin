/** Where a key goes during a recording (D73). Settings hides the live view, and a hidden
 * field loses its focus. Notes typed after Back then went nowhere. This decides which
 * key presses the notes take back. It is pure, so a test can run it without a page. */
export interface KeyFacts {
  key: string;
  /** The key press already has a handler that called preventDefault. */
  defaultPrevented: boolean;
  /** An input method is composing text. */
  composing: boolean;
  meta: boolean;
  ctrl: boolean;
  alt: boolean;
  /** The key went to a field you can type in. */
  inEditable: boolean;
  /** The key went to the bare page, with no element focused. */
  onBarePage: boolean;
}

/** True when the notes should take this key. Shortcuts carry Cmd, Ctrl or Alt, so they
 * pass. Space presses a focused button, so only a bare page hands it to the notes. */
export function keyGoesToNotes(k: KeyFacts): boolean {
  if (k.defaultPrevented || k.composing || k.meta || k.ctrl || k.alt || k.inEditable) return false;
  if (Array.from(k.key).length !== 1) return false;
  if (k.key === " " && !k.onBarePage) return false;
  return true;
}

export function isEditable(el: EventTarget | null): boolean {
  return el instanceof HTMLElement && (el.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName));
}
