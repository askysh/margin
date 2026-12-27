/** Drag rows of the list onto a folder. Pointer events, not HTML drag and drop: the webview
 * on Windows gives those to the app window, which other features need for files. */

const START = 6;

/** Call it on pointerdown. `onDrop` gets the `data-place` under the pointer at the end. */
export function dragMeetings(e: React.PointerEvent, label: string, onDrop: (place: string) => void) {
  if (e.button !== 0 || e.pointerType === "touch") return;
  const from = { x: e.clientX, y: e.clientY };
  let ghost: HTMLElement | null = null;
  let target: Element | null = null;

  const over = (x: number, y: number) => document.elementFromPoint(x, y)?.closest("[data-place]") ?? null;
  const mark = (next: Element | null) => {
    if (next === target) return;
    target?.classList.remove("drop");
    next?.classList.add("drop");
    target = next;
  };
  const move = (m: PointerEvent) => {
    if (!ghost) {
      if (Math.hypot(m.clientX - from.x, m.clientY - from.y) < START) return;
      ghost = document.createElement("div");
      ghost.className = "drag-ghost";
      ghost.textContent = label;
      document.body.append(ghost);
      document.body.classList.add("is-dragging");
    }
    m.preventDefault();
    ghost.style.transform = `translate(${m.clientX + 12}px, ${m.clientY + 10}px)`;
    mark(over(m.clientX, m.clientY));
  };
  const end = (place: string | null) => {
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", up);
    window.removeEventListener("pointercancel", cancel);
    window.removeEventListener("keydown", esc, true);
    mark(null);
    document.body.classList.remove("is-dragging");
    if (!ghost) return;
    ghost.remove();
    // The browser still sends the click of this press. It must not open the row.
    const swallow = (c: Event) => { c.preventDefault(); c.stopPropagation(); };
    window.addEventListener("click", swallow, { capture: true, once: true });
    window.setTimeout(() => window.removeEventListener("click", swallow, { capture: true }), 0);
    if (place !== null) onDrop(place);
  };
  const up = () => end(target?.getAttribute("data-place") ?? null);
  const cancel = () => end(null);
  const esc = (k: KeyboardEvent) => {
    if (k.key !== "Escape" || !ghost) return;
    k.preventDefault();
    k.stopPropagation();
    end(null);
  };
  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", up);
  window.addEventListener("pointercancel", cancel);
  window.addEventListener("keydown", esc, true);
}
