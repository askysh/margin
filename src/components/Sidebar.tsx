import { memo, useEffect, useMemo, useState } from "react";
import { api, type Job, type MeetingSummary } from "../api";
import type { Selection } from "../App";
import { clock, groupLabel, rowTime } from "../util";
import { jobSelection } from "../jobs";
import { personName, samePerson } from "../people";
import { durationText } from "../times";
import { isNote, jobTitle } from "../added";
import { Logo } from "./Logo";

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

  const groups = useMemo(() => {
    // A meeting that is still finishing shows once, as its job row.
    const finishing = new Set(jobs.map((j) => j.output_path));
    const shown = meetings.filter((m) => !finishing.has(m.path) && (!hits || hits.has(m.path)) && (!person || m.people.some((p) => samePerson(p, person))));
    const out: Group[] = [];
    for (const m of shown) {
      const label = groupLabel(m.date);
      const last = out[out.length - 1];
      if (last?.label === label) last.items.push(m);
      else out.push({ label, items: [m] });
    }
    return out;
  }, [meetings, jobs, hits, person]);

  const selectedPath = selection.type === "meeting" ? selection.path : null;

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

        <MeetingRows groups={groups} hits={hits} selectedPath={selectedPath} onSelect={onSelect} />
        {hits && groups.length === 0 && <p className="list-empty">No meetings mention “{query.trim()}”.</p>}
        {!hits && !person && !recording && jobs.length === 0 && groups.length === 0 && <p className="list-empty">Your meetings show here.</p>}
        {!hits && person && groups.length === 0 && <p className="list-empty">No meetings with {personName(person)}.</p>}
      </nav>
    </aside>
  );
}

type Group = { label: string; items: MeetingSummary[] };

/** The library rows. Memoised: a recording's clock ticks twice a second, and the rows
 * don't need to re-render for it. */
const MeetingRows = memo(function MeetingRows({ groups, hits, selectedPath, onSelect }: {
  groups: Group[];
  hits: Map<string, string> | null;
  selectedPath: string | null;
  onSelect: (s: Selection) => void;
}) {
  return (
    <>
      {groups.map((g) => (
        <div key={g.label} className="group">
          <div className="group-label">{g.label}</div>
          {g.items.map((m) => (
            <button
              key={m.path}
              className={`row ${selectedPath === m.path ? "selected" : ""}`}
              onClick={() => onSelect({ type: "meeting", path: m.path })}
            >
              <span className="row-title" title={m.title}>{m.title}</span>
              <span className="row-meta">
                {/* One text run: a flex row drops the space at the start of a span. */}
                <span className="mono">{[rowTime(m.date), durationText(m.duration)].filter(Boolean).join(" · ")}</span>
                {isNote(m) && <span>&nbsp;· Note</span>}
              </span>
              {hits?.get(m.path) && <span className="row-hit">{hits.get(m.path)}</span>}
            </button>
          ))}
        </div>
      ))}
    </>
  );
});
