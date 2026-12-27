import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { HIDDEN, NOT_SORTED } from "../folders";
import { Dot, useFolders } from "./Folders";

/** The places that a meeting can go to, at the pointer, under the folder chip, or beside
 * the row that has the focus. Up, Down, Home, End and Escape work as in a system menu. */
export function MoveMenu({ paths, from, at, onClose }: { paths: string[]; from: string; at: { x: number; y: number }; onClose: () => void }) {
  const { started, folders, move, newFolder } = useFolders();
  const box = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState(at);
  // Where the focus was, for Escape and for after the move.
  const opener = useRef(document.activeElement as HTMLElement | null);

  useLayoutEffect(() => {
    const r = box.current?.getBoundingClientRect();
    if (r) setPos({ x: Math.max(8, Math.min(at.x, window.innerWidth - r.width - 8)), y: Math.max(8, Math.min(at.y, window.innerHeight - r.height - 8)) });
    box.current?.querySelector<HTMLElement>("button")?.focus();
  }, [at]);

  useEffect(() => {
    const away = (e: Event) => !box.current?.contains(e.target as Node) && onClose();
    window.addEventListener("mousedown", away);
    window.addEventListener("blur", onClose);
    window.addEventListener("resize", onClose);
    return () => {
      window.removeEventListener("mousedown", away);
      window.removeEventListener("blur", onClose);
      window.removeEventListener("resize", onClose);
    };
  }, [onClose]);

  const pick = (run: () => void) => {
    onClose();
    opener.current?.focus();
    run();
  };
  const keys = (e: React.KeyboardEvent) => {
    if (e.key === "Escape" || e.key === "Tab") {
      e.preventDefault();
      e.stopPropagation();
      pick(() => {});
      return;
    }
    const items = [...(box.current?.querySelectorAll<HTMLButtonElement>("button") ?? [])];
    const now = items.indexOf(document.activeElement as HTMLButtonElement);
    const to = { ArrowDown: (now + 1) % items.length, ArrowUp: (now - 1 + items.length) % items.length, Home: 0, End: items.length - 1 }[e.key];
    if (to === undefined) return;
    e.preventDefault();
    e.stopPropagation();
    items[to].focus();
  };

  const place = (id: string, name: string, color?: string) => (
    <button key={id} role="menuitemradio" aria-checked={from === id} onClick={() => pick(() => from !== id && move(paths, id))}>
      <Dot color={color} open={!color} />
      <strong>{name}</strong>
      {from === id && <span className="move-now" aria-hidden>✓</span>}
    </button>
  );

  return (
    <div ref={box} className="menu move-menu" role="menu" aria-label={paths.length > 1 ? `Move ${paths.length} meetings` : "Move this meeting"} style={{ left: pos.x, top: pos.y }} onKeyDown={keys} onContextMenu={(e) => e.preventDefault()}>
      {started && <div className="move-label">{paths.length > 1 ? `Move ${paths.length} meetings to` : "Move to"}</div>}
      {folders.map((f) => place(f.id, f.name, f.color))}
      {started && place(NOT_SORTED, "Not sorted")}
      <button role="menuitem" onClick={() => pick(() => newFolder(paths))}><span className="move-plus" aria-hidden>+</span><strong>{started ? "New folder…" : "Move to a new folder…"}</strong></button>
      <hr />
      {from === HIDDEN ? (
        <button role="menuitem" onClick={() => pick(() => move(paths, "back"))}><strong>Unhide</strong></button>
      ) : (
        <button role="menuitem" onClick={() => pick(() => move(paths, HIDDEN))}><strong>Hide</strong></button>
      )}
    </div>
  );
}
