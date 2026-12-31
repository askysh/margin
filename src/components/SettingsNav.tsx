import { useEffect, useRef, type KeyboardEvent } from "react";
import { SettingsIcons } from "./SettingsIcons";
import { showsUpdates, useUpdateStatus } from "./Updates";

/** The sections in nav order (D154). "Meetings" follows a meeting from the microphone to the
 * summary. "Connections" is what Margin gets from other apps, or gives to them. */
const GROUPS = [
  { title: null, sections: [{ id: "general", label: "General" }] },
  {
    title: "Meetings",
    sections: [
      { id: "recording", label: "Recording" },
      { id: "transcription", label: "Transcription" },
      { id: "speakers", label: "Speakers" },
      { id: "summaries", label: "Summaries" },
    ],
  },
  {
    title: "Connections",
    sections: [
      { id: "calendar", label: "Calendar" },
      { id: "phone", label: "Phone recordings" },
      { id: "claude", label: "Claude" },
    ],
  },
  { title: null, sections: [{ id: "about", label: "About and updates" }] },
] as const;

export type SectionId = (typeof GROUPS)[number]["sections"][number]["id"];

interface Props {
  section: SectionId;
  onSection: (s: SectionId) => void;
  onBack: () => void;
}

/** Replaces the meeting list while Settings is open, the way T3 Code's settings route does. */
export function SettingsNav({ section, onSection, onBack }: Props) {
  const list = useRef<HTMLDivElement>(null);
  const [updates] = useUpdateStatus();
  const nameOf = (s: { id: SectionId; label: string }) => (s.id === "about" && !showsUpdates(updates) ? "About" : s.label);
  // Opening Settings puts focus in the nav, so the arrow keys work straight away.
  useEffect(() => list.current?.querySelector<HTMLButtonElement>("[aria-current]")?.focus({ preventScroll: true }), []);

  return (
    <aside className="sidebar set-nav">
      <div className="sidebar-top" data-tauri-drag-region />
      <button className="set-nav-back" onClick={onBack} title="Back (Esc)" aria-label="Back" aria-keyshortcuts="Escape">
        <span className="set-nav-icon">{SettingsIcons.back()}</span>
        <span className="set-nav-label">Back</span>
        <kbd className="row-kbd" aria-hidden>esc</kbd>
      </button>
      <nav aria-label="Settings sections" className="set-nav-list">
        <div ref={list} onKeyDown={arrowKeys}>
          {GROUPS.map((g) => (
            <section key={g.sections[0].id} aria-label={g.title ?? undefined}>
              {g.title && <h2 className="set-nav-title">{g.title}</h2>}
              <ul>
                {g.sections.map((s) => (
                  <li key={s.id}>
                    <button
                      className="set-nav-item"
                      aria-current={s.id === section ? "page" : undefined}
                      tabIndex={s.id === section ? 0 : -1}
                      // A narrow window hides the label and shows only the icon.
                      aria-label={nameOf(s)}
                      title={nameOf(s)}
                      onClick={() => onSection(s.id)}
                    >
                      <span className="set-nav-icon">{SettingsIcons[s.id]()}</span>
                      <span className="set-nav-label">{nameOf(s)}</span>
                    </button>
                  </li>
                ))}
              </ul>
            </section>
          ))}
        </div>
      </nav>
    </aside>
  );
}

/** One Tab stop for the list; Up, Down, Home and End move focus without opening a section. */
function arrowKeys(e: KeyboardEvent<HTMLDivElement>) {
  const items = Array.from(e.currentTarget.querySelectorAll<HTMLButtonElement>("button"));
  const at = items.indexOf(e.target as HTMLButtonElement);
  if (at < 0) return;
  const moves: Record<string, number> = { ArrowDown: Math.min(at + 1, items.length - 1), ArrowUp: Math.max(at - 1, 0), Home: 0, End: items.length - 1 };
  const to = moves[e.key];
  if (to === undefined) return;
  e.preventDefault();
  items[to].focus();
}
