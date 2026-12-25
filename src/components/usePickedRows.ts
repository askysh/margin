import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { MeetingSummary } from "../api";
import { actOn, NO_PICKS, rangePick, togglePick, type Picks } from "../folders";
import { dragMeetings } from "../dragMeetings";
import { hasModKey } from "../platform";
import { useFolders } from "./Folders";

/** What a row of the list does besides opening its meeting: pick several (⌘ or Ctrl, Shift),
 * the menu (right-click, or ⌘⇧M / Ctrl+Shift+M on the row with the focus), drag onto a
 * folder, and Up and Down between the rows. */
export function usePickedRows(shown: MeetingSummary[], openPath: string | null, onOpen: (path: string) => void) {
  const { move, openMenu } = useFolders();
  const [picks, setPicks] = useState<Picks>(NO_PICKS);
  // The handlers stay the same between renders, so the memoised rows don't render again.
  const now = useRef({ picks, shown, openPath, onOpen, move, openMenu });
  now.current = { picks, shown, openPath, onOpen, move, openMenu };

  // A pick that is no longer in the list is no pick.
  const order = useMemo(() => shown.map((m) => m.path), [shown]);
  useEffect(() => setPicks((p) => (p.paths.every((x) => order.includes(x)) ? p : { ...p, paths: p.paths.filter((x) => order.includes(x)) })), [order]);
  const clear = useCallback(() => setPicks(NO_PICKS), []);

  const menuAt = useCallback((paths: string[], at: { x: number; y: number }) => {
    const places = new Set(now.current.shown.filter((m) => paths.includes(m.path)).map((m) => m.folder));
    // Meetings of more than one folder have no folder with a check mark.
    now.current.openMenu(paths, places.size === 1 ? [...places][0] : "*", at);
  }, []);

  const rows = useMemo(() => ({
    onClick: (e: React.MouseEvent, path: string) => {
      const n = now.current;
      if (e.shiftKey) return setPicks(rangePick(n.picks, n.shown.map((m) => m.path), path, n.openPath));
      if (hasModKey(e)) return setPicks(togglePick(n.picks, path, n.openPath));
      setPicks({ paths: [], anchor: path });
      n.onOpen(path);
    },
    onContextMenu: (e: React.MouseEvent, path: string) => {
      e.preventDefault();
      const paths = actOn(now.current.picks, path);
      // The keyboard's menu key has no pointer place: use the row.
      const r = e.currentTarget.getBoundingClientRect();
      const pointer = e.clientX > 0 && e.clientY >= r.top && e.clientY <= r.bottom;
      menuAt(paths, pointer ? { x: e.clientX, y: e.clientY } : { x: r.left + 16, y: r.bottom });
    },
    onPointerDown: (e: React.PointerEvent, m: MeetingSummary) => {
      const paths = actOn(now.current.picks, m.path);
      dragMeetings(e, paths.length > 1 ? `${paths.length} meetings` : m.title, (place) => {
        now.current.move(paths, place);
        setPicks(NO_PICKS);
      });
    },
    onKeyDown: (e: React.KeyboardEvent, path: string) => {
      const n = now.current;
      const el = e.currentTarget as HTMLElement;
      if (hasModKey(e) && e.shiftKey && e.key.toLowerCase() === "m") {
        e.preventDefault();
        const r = el.getBoundingClientRect();
        return menuAt(actOn(n.picks, path), { x: r.left + 16, y: r.bottom });
      }
      if (e.key === "Escape" && n.picks.paths.length > 0) {
        e.preventDefault();
        return setPicks(NO_PICKS);
      }
      const step = { ArrowDown: 1, ArrowUp: -1 }[e.key];
      if (!step) return;
      e.preventDefault();
      const all = [...document.querySelectorAll<HTMLElement>("[data-meeting]")];
      const next = all[all.indexOf(el) + step];
      if (!next) return;
      next.focus();
      if (e.shiftKey) setPicks(rangePick(n.picks.anchor ? n.picks : { paths: [], anchor: path }, n.shown.map((m) => m.path), next.dataset.meeting!, null));
    },
  }), [menuAt]);

  return { picked: picks.paths, clear, rows, menuAt };
}

export type RowHandlers = ReturnType<typeof usePickedRows>["rows"];
