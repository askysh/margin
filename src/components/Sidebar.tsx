import { memo, useEffect, useMemo, useRef, useState } from "react";
import { api, type Job, type MeetingSummary, type SearchDates, type SearchHit } from "../api";
import type { Selection } from "../App";
import { clock, groupLabel, rowTime } from "../util";
import { jobSelection } from "../jobs";
import { personName, samePerson } from "../people";
import { daysText, durationText } from "../times";
import { isNote, jobTitle } from "../added";
import { Logo } from "./Logo";
import { ALL, emptyText, HIDDEN, inPlace, NOT_SORTED, placeName, type Place } from "../folders";
import { keys } from "../platform";
import { FolderList } from "./FolderList";
import { Dot, useFolders } from "./Folders";
import { usePickedRows, type RowHandlers } from "./usePickedRows";

interface Props {
  meetings: MeetingSummary[];
  jobs: Job[];
  selection: Selection;
  recording: boolean;
  recordingTitle: string | null;
  /** The recording is on hold (D205): nothing is recorded until Resume. */
  held: boolean;
  elapsed: number;
  onSelect: (s: Selection) => void;
  /** Open the home page of a place. `searching` keeps the drawer open over it, on the results. */
  onHome: (searching?: boolean) => void;
  /** Show only meetings with this attendee. */
  person: string | null;
  onPerson: (p: string | null) => void;
}

export function Sidebar({ meetings, jobs, selection, recording, recordingTitle, held, elapsed, onSelect, onHome, person, onPerson }: Props) {
  const [query, setQuery] = useState("");
  const [hits, setHits] = useState<Map<string, SearchHit> | null>(null);
  // The spelling that the search used instead of the query (D93), and the days that it took
  // from the words (D120).
  const [corrected, setCorrected] = useState<string | null>(null);
  // Search by meaning found something (D216): hits in rank-fusion order, and the ones only
  // meaning found. Null when the hits are word hits only, which keep the date groups.
  const [ranked, setRanked] = useState<{ order: string[]; byMeaning: Set<string> } | null>(null);
  const [dates, setDates] = useState<SearchDates | null>(null);
  const { started, folders, place, setPlace } = useFolders();
  // A search looks in the chosen folder. One click makes it look everywhere (D120).
  const [everywhere, setEverywhere] = useState(false);
  useEffect(() => setEverywhere(false), [place]);
  const searched = everywhere ? ALL : place;
  const typed = !!query.trim();
  useEffect(() => {
    if (!typed) setEverywhere(false);
  }, [typed]);

  const openPlace = (to: Place) => {
    setPlace(to);
    setEverywhere(false);
    onHome(typed);
  };

  useEffect(() => {
    const q = query.trim();
    if (!q) {
      setHits(null);
      setCorrected(null);
      setRanked(null);
      setDates(null);
      return;
    }
    let cancelled = false;
    const t = setTimeout(() => {
      api
        .search(q, searched)
        .then((r) => {
          if (cancelled) return;
          setHits(new Map(r.hits.map((h) => [h.path, h])));
          setCorrected(r.corrected);
          const byMeaning = new Set(r.hits.filter((h) => h.by_meaning).map((h) => h.path));
          setRanked(byMeaning.size ? { order: r.hits.map((h) => h.path), byMeaning } : null);
          setDates(r.dates ?? null);
        })
        .catch(() => {
          if (cancelled) return;
          setHits(new Map());
          setCorrected(null);
          setRanked(null);
          setDates(null);
        });
    }, 180);
    return () => {
      cancelled = true;
      clearTimeout(t);
    };
  }, [query, searched]);

  const shown = useMemo(() => {
    // A meeting that is still finishing shows once, as its job row.
    const finishing = new Set(jobs.map((j) => j.output_path));
    // Hidden meetings show only when Hidden is where you look.
    return meetings.filter((m) => !finishing.has(m.path) && inPlace(m, hits ? searched : place) && (!hits || hits.has(m.path)) && (!person || m.people.some((p) => samePerson(p, person))));
  }, [meetings, jobs, hits, person, place, searched]);

  const groups = useMemo(() => {
    if (ranked) {
      const byPath = new Map(shown.map((m) => [m.path, m]));
      const items = ranked.order.flatMap((p) => byPath.get(p) ?? []);
      return items.length ? [{ label: "Best matches", items }] : [];
    }
    const out: Group[] = [];
    for (const m of shown) {
      const label = groupLabel(m.date);
      const last = out[out.length - 1];
      if (last?.label === label) last.items.push(m);
      else out.push({ label, items: [m] });
    }
    return out;
  }, [shown, ranked]);

  const selectedPath = selection.type === "meeting" ? selection.path : null;
  // A search result opens at its line. The number lets a second click go there again.
  const found = useRef({ hits, n: 0 });
  found.current.hits = hits;
  const { picked, clear, rows, menuAt } = usePickedRows(shown, selectedPath, (path) => {
    const at = found.current.hits?.get(path)?.at;
    onSelect({ type: "meeting", path, find: at && { ...at, n: ++found.current.n } });
  });
  // The folder of each hit, by its colour and name (D107).
  const where = useMemo(() => (hits && started && searched === ALL ? (id: string) => ({ name: placeName(folders, id), color: folders.find((f) => f.id === id)?.color }) : null), [hits, started, folders, searched]);

  return (
    <aside className="sidebar">
      <div className="sidebar-top" data-tauri-drag-region>
        <button className="icon-btn sidebar-brand" aria-label="Home" title={`Home (${keys("⌘⇧H", "Ctrl+Shift+H")})`} onClick={() => { setPlace(ALL); onHome(); }}>
          <Logo size={20} />
        </button>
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
      {hits && dates && (
        <p className="search-note" role="status">
          {dates.none
            ? `No meetings ${daysText(dates.from, dates.to, new Date())}.${shown.length > 0 ? " Showing results for the words." : ""}`
            : `Showing meetings ${daysText(dates.from, dates.to, new Date())}${dates.word ? `, and the word “${dates.word}”` : ""}`}
        </p>
      )}
      {hits && corrected && <p className="search-note" role="status">Showing results for “{corrected}”</p>}
      {hits && started && place !== ALL && (
        <p className="search-note">
          {everywhere ? "Searching everywhere. " : `In ${placeName(folders, place)}. `}
          <button className="link-btn" onClick={() => setEverywhere((e) => !e)}>
            {everywhere ? `Only ${placeName(folders, place)}` : "Search everywhere"}
          </button>
        </p>
      )}
      {person && (
        <div className="filter-pill" role="status">
          <span title={person}>With <strong>{personName(person)}</strong></span>
          <button className="icon-btn small" aria-label="Show all meetings" onClick={() => onPerson(null)}>×</button>
        </div>
      )}

      <FolderList meetings={meetings} searching={!!hits && everywhere} onOpen={openPlace} />

      <nav className="list" aria-label="Meetings">
        {recording && (
          <button className={`row row-live${held ? " held" : ""} ${selection.type === "live" ? "selected" : ""}`} onClick={() => onSelect({ type: "live" })}>
            <span className="row-title"><span className="rec-dot small" aria-hidden />{recordingTitle || (held ? "Recording" : "Recording now")}</span>
            <span className="row-meta mono">{held ? `On hold · ${clock(elapsed)}` : clock(elapsed)}</span>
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

        <MeetingRows groups={groups} hits={hits} byMeaning={ranked?.byMeaning ?? null} selectedPath={selectedPath} picked={picked} rows={rows} where={where} />
        {hits && groups.length === 0 && !dates?.none && <p className="list-empty">No meetings mention “{query.trim()}”.</p>}
        {!hits && !person && !recording && jobs.length === 0 && place === ALL && groups.length === 0 && <p className="list-empty">Your meetings show here.</p>}
        {!hits && person && groups.length === 0 && <p className="list-empty">No meetings with {personName(person)}.</p>}
        {!hits && !person && place !== ALL && groups.length === 0 && (
          <p className="list-empty">{place === HIDDEN || place === NOT_SORTED ? emptyText(place) : "Drag a meeting here, or right-click it."}</p>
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
const MeetingRows = memo(function MeetingRows({ groups, hits, byMeaning, selectedPath, picked, rows, where }: {
  groups: Group[];
  hits: Map<string, SearchHit> | null;
  byMeaning: Set<string> | null;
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
                {byMeaning?.has(m.path) && <span title="No word matched. Search by meaning found it.">&nbsp;· by meaning</span>}
                {m.conflict_of && <span className="row-conflict" title="Your sync app kept two versions of this meeting">&nbsp;· conflict copy</span>}
              </span>
              {where && <span className="row-where"><Dot color={where(m.folder).color} open={!where(m.folder).color} />{where(m.folder).name}</span>}
              {hits?.get(m.path)?.excerpt && <span className="row-hit">{hits.get(m.path)!.excerpt}</span>}
            </button>
          ))}
        </div>
      ))}
    </>
  );
});
