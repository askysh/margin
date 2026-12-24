import { memo, useEffect, useMemo, useState } from "react";
import { api, type Job, type MeetingSummary } from "../api";
import type { Selection } from "../App";
import { clock, groupLabel, rowTime } from "../util";
import { jobSelection } from "../jobs";
import { personName, samePerson } from "../people";
import { durationText } from "../times";
import { isNote, jobTitle } from "../added";
import { Logo } from "./Logo";
import { ALL, HIDDEN, inPlace, NOT_SORTED, placeName } from "../folders";
import { FolderList } from "./FolderList";
import { Dot, useFolders } from "./Folders";
import { usePickedRows, type RowHandlers } from "./usePickedRows";

interface Props {
  meetings: MeetingSummary[];
  jobs: Job[];
  selection: Selection;
  recording: boolean;
  recordingTitle: string | null;
  elapsed: number;
  onSelect: (s: Selection) => void;
  /** Show only meetings with this attendee. */
  person: string | null;
  onPerson: (p: string | null) => void;
}

export function Sidebar({ meetings, jobs, selection, recording, recordingTitle, elapsed, onSelect, person, onPerson }: Props) {
  const [query, setQuery] = useState("");
  const [hits, setHits] = useState<Map<string, string> | null>(null);
  // The spelling that the search used instead of the query (D93).
  const [corrected, setCorrected] = useState<string | null>(null);

  useEffect(() => {
    const q = query.trim();
    if (!q) {
      setHits(null);
      setCorrected(null);
      return;
    }
    let cancelled = false;
    const t = setTimeout(() => {
      api
        .search(q)
        .then((r) => {
          if (cancelled) return;
          setHits(new Map(r.hits.map((h) => [h.path, h.excerpt])));
          setCorrected(r.corrected);
        })
        .catch(() => {
          if (cancelled) return;
          setHits(new Map());
          setCorrected(null);
        });
    }, 180);
    return () => {
      cancelled = true;
      clearTimeout(t);
    };
  }, [query]);

  const { started, folders, place } = useFolders();
  const shown = useMemo(() => {
    // A meeting that is still finishing shows once, as its job row.
    const finishing = new Set(jobs.map((j) => j.output_path));
    // A search looks everywhere but in Hidden, whatever folder is open.
    return meetings.filter((m) => !finishing.has(m.path) && (hits ? hits.has(m.path) && m.folder !== HIDDEN : inPlace(m, place)) && (!person || m.people.some((p) => samePerson(p, person))));
  }, [meetings, jobs, hits, person, place]);

  const groups = useMemo(() => {
    const out: Group[] = [];
    for (const m of shown) {
      const label = groupLabel(m.date);
      const last = out[out.length - 1];
      if (last?.label === label) last.items.push(m);
      else out.push({ label, items: [m] });
    }
    return out;
  }, [shown]);

  const selectedPath = selection.type === "meeting" ? selection.path : null;
  const { picked, clear, rows, menuAt } = usePickedRows(shown, selectedPath, (path) => onSelect({ type: "meeting", path }));
  // The folder of each hit, by its colour and name (D107).
  const where = useMemo(() => (hits && started ? (id: string) => ({ name: placeName(folders, id), color: folders.find((f) => f.id === id)?.color }) : null), [hits, started, folders]);

  return (
    <aside className="sidebar">
      <div className="sidebar-top" data-tauri-drag-region>
        <span className="sidebar-brand"><Logo size={20} /></span>
      </div>
      <label className="search">
        <svg width="13" height="13" viewBox="0 0 16 16" aria-hidden><circle cx="7" cy="7" r="5" stroke="currentColor" strokeWidth="1.6" fill="none" /><path d="M11 11l3.5 3.5" stroke="currentColor" strokeWidth="1.6" /></svg>
        <input
          placeholder="Search words or people"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => e.key === "Escape" && setQuery("")}
          aria-label="Search meetings"
        />
      </label>
      {hits && corrected && <p className="search-corrected" role="status">Showing results for “{corrected}”</p>}
      {person && (
        <div className="filter-pill" role="status">
          <span title={person}>With <strong>{personName(person)}</strong></span>
          <button className="icon-btn small" aria-label="Show all meetings" onClick={() => onPerson(null)}>×</button>
        </div>
      )}

      <FolderList meetings={meetings} searching={!!hits} />

      <nav className="list" aria-label="Meetings">
        {recording && (
          <button className={`row row-live ${selection.type === "live" ? "selected" : ""}`} onClick={() => onSelect({ type: "live" })}>
            <span className="row-title"><span className="rec-dot small" aria-hidden />{recordingTitle || "Recording now"}</span>
            <span className="row-meta mono">{clock(elapsed)}</span>
          </button>
        )}
        {jobs.map((j) => (
          <button
            key={j.id}
            className={`row row-job ${(selection.type === "processing" && selection.jobId === j.id) || (!!j.output_path && selectedPath === j.output_path) ? "selected" : ""}`}
            onClick={() => onSelect(jobSelection(j))}
          >
            <span className="row-title" title={jobTitle(j)}>{jobTitle(j)}</span>
            {j.state === "failed" ? (
              <span className="row-meta">Couldn't process</span>
            ) : (
              <span className="row-meta"><span className="spinner" aria-hidden />{j.stage ?? "Processing"}</span>
            )}
          </button>
        ))}

        <MeetingRows groups={groups} hits={hits} selectedPath={selectedPath} picked={picked} rows={rows} where={where} />
        {hits && groups.length === 0 && <p className="list-empty">No meetings mention “{query.trim()}”.</p>}
        {!hits && !person && !recording && jobs.length === 0 && place === ALL && groups.length === 0 && <p className="list-empty">Your meetings show here.</p>}
        {!hits && person && groups.length === 0 && <p className="list-empty">No meetings with {personName(person)}.</p>}
        {!hits && !person && place !== ALL && groups.length === 0 && (
          <p className="list-empty">{place === HIDDEN ? "No hidden meetings." : place === NOT_SORTED ? "Every meeting is in a folder." : "Drag a meeting here, or right-click it."}</p>
        )}
      </nav>
      {picked.length > 1 && (
        <div className="picked-bar" role="status">
          <span>{picked.length} selected</span>
          <button className="btn btn-quiet" aria-haspopup="menu" onClick={(e) => { const r = e.currentTarget.getBoundingClientRect(); menuAt(picked, { x: r.left, y: r.top - 8 }); }}>Move…</button>
          <button className="icon-btn small" aria-label="Clear the selection" title="Clear the selection (Esc)" onClick={clear}>×</button>
        </div>
      )}
    </aside>
  );
}

type Group = { label: string; items: MeetingSummary[] };

/** The library rows. Memoised: a recording's clock ticks twice a second, and the rows
 * don't need to re-render for it. */
const MeetingRows = memo(function MeetingRows({ groups, hits, selectedPath, picked, rows, where }: {
  groups: Group[];
  hits: Map<string, string> | null;
  selectedPath: string | null;
  picked: string[];
  rows: RowHandlers;
  /** Names the folder of a row. Null when the rows need no folder. */
  where: ((id: string) => { name: string; color?: string }) | null;
}) {
  return (
    <>
      {groups.map((g) => (
        <div key={g.label} className="group">
          <div className="group-label">{g.label}</div>
          {g.items.map((m) => (
            <button
              key={m.path}
              className={`row ${(picked.length > 0 ? picked.includes(m.path) : selectedPath === m.path) ? "selected" : ""}`}
              data-meeting={m.path}
              aria-pressed={picked.length > 1 ? picked.includes(m.path) : undefined}
              onClick={(e) => rows.onClick(e, m.path)}
              onContextMenu={(e) => rows.onContextMenu(e, m.path)}
              onPointerDown={(e) => rows.onPointerDown(e, m)}
              onKeyDown={(e) => rows.onKeyDown(e, m.path)}
            >
              <span className="row-title" title={m.title}>{m.title}</span>
              <span className="row-meta">
                {/* One text run: a flex row drops the space at the start of a span. */}
                <span className="mono">{[rowTime(m.date), durationText(m.duration)].filter(Boolean).join(" · ")}</span>
                {isNote(m) && <span>&nbsp;· Note</span>}
              </span>
              {where && <span className="row-where"><Dot color={where(m.folder).color} open={!where(m.folder).color} />{where(m.folder).name}</span>}
              {hits?.get(m.path) && <span className="row-hit">{hits.get(m.path)}</span>}
            </button>
          ))}
        </div>
      ))}
    </>
  );
});
