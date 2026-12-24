import { useEffect, useState } from "react";
import { api, type CalendarOffer, type Job, type Kind, type MeetingSummary } from "../api";
import type { Selection } from "../App";
import { homeList, type HomeRow } from "../home";
import { eventTime } from "../times";
import { copyText, rowTime, shortTime, tildify } from "../util";
import { placeName } from "../folders";
import { Dot, useFolders } from "./Folders";
import { Logo } from "./Logo";
import { DownloadProgress } from "./Models";
import { canRecordCalls, hasCalendar, TRAY } from "../platform";

interface Props {
  meetings: MeetingSummary[];
  jobs: Job[];
  outputDir: string;
  orphanedDraft: string | null;
  onDismissDraft: () => void;
  onStart: (k: Kind, offer?: CalendarOffer) => void;
  onOpen: (s: Selection) => void;
  busy: boolean;
  /** "Start notes from my calendar" is on. */
  calendar: boolean;
}

/** How many events of the rest of the day show. */
const EVENTS = 3;

/** The start page: what you need today (D119). With no meeting yet, it says what Margin does. */
export function Home({ meetings, jobs, outputDir, orphanedDraft, onDismissDraft, onStart, onOpen, busy, calendar }: Props) {
  const events = useToday(calendar && hasCalendar);
  const first = meetings.length === 0 && jobs.length === 0;
  const now = new Date();
  const list = homeList(meetings, jobs, now);

  return (
    <div className="page page-home">
      <div className="home-inner">
        {orphanedDraft && (
          <div className="callout">
            <p><strong>Notes from an interrupted recording.</strong> Margin closed before the meeting was saved. Here's what you typed:</p>
            <pre className="notes notes-static">{orphanedDraft}</pre>
            <div className="row-actions">
              <button className="btn btn-quiet" onClick={() => copyText(orphanedDraft)}>Copy</button>
              <button className="btn btn-quiet" onClick={onDismissDraft}>Discard</button>
            </div>
          </div>
        )}
        {first ? (
          <>
            <div className="home-logo"><Logo size={48} /></div>
            <h1 className="home-title">Your first meeting starts here.</h1>
            <p className="home-body">
              Start recording when the meeting begins and type notes in your own words. Margin writes the transcript,
              tells speakers apart and saves everything to <span className="path">{tildify(outputDir)}</span>.
            </p>
          </>
        ) : (
          <h1 className="home-title home-today">{new Intl.DateTimeFormat(undefined, { weekday: "long", day: "numeric", month: "long" }).format(now)}</h1>
        )}
        <DownloadProgress compact hideWhenReady pendingNote="Recording starts working when the speech models are downloaded." />
        {first ? (
          <>
            <div className="home-choices">
              <button className="choice" onClick={() => onStart("call")} disabled={busy || !canRecordCalls}>
                <span className="choice-title">Record a call</span>
                <span className="choice-body">
                  {canRecordCalls
                    ? "Zoom, Meet, Teams, or any app. Captures your mic and the other people."
                    : "Not on Windows yet. Margin cannot record the other people on a call."}
                </span>
              </button>
              <button className="choice" onClick={() => onStart("in-person")} disabled={busy}>
                <span className="choice-title">Record in person</span>
                <span className="choice-body">Mic only, for a meeting around a table.</span>
              </button>
            </div>
            <p className="quiet-note">You can also start and stop from the {TRAY}.</p>
          </>
        ) : (
          <div className="home-record">
            <button className={`btn ${canRecordCalls ? "btn-primary" : "btn-quiet"}`} onClick={() => onStart("call")} disabled={busy || !canRecordCalls} title={canRecordCalls ? "Your mic and the other people on the call" : "Not on Windows yet"}>
              Record a call
            </button>
            <button className={`btn ${canRecordCalls ? "btn-quiet" : "btn-primary"}`} onClick={() => onStart("in-person")} disabled={busy} title="Mic only, for a meeting around a table">
              Record in person
            </button>
          </div>
        )}

        {events.length > 0 && (
          <section className="home-section" aria-label="Next on your calendar">
            <h2 className="eyebrow">Next on your calendar</h2>
            <ul className="home-list">
              {events.slice(0, EVENTS).map((e, i) => (
                <li key={`${e.start}|${e.title}`} className="home-row home-event">
                  <span className="home-time mono">{eventTime(e.start)}</span>
                  <span className="home-name" title={e.title}>{e.title}</span>
                  {i === 0 && canRecordCalls && (
                    <button className="btn btn-quiet btn-sm" onClick={() => onStart("call", e)} disabled={busy}>Record call</button>
                  )}
                </li>
              ))}
            </ul>
          </section>
        )}

        {!first && (
          <section className="home-section" aria-label="Today">
            <h2 className="eyebrow">Today</h2>
            {list.today.length > 0 ? <Rows rows={list.today} now={now} onOpen={onOpen} /> : <p className="home-calm">No meetings recorded yet today.</p>}
          </section>
        )}
        {list.recent.length > 0 && (
          <section className="home-section" aria-label="Your last meetings">
            <h2 className="eyebrow">Last meetings</h2>
            <Rows rows={list.recent} now={now} onOpen={onOpen} />
          </section>
        )}
      </div>
    </div>
  );
}

function Rows({ rows, now, onOpen }: { rows: HomeRow[]; now: Date; onOpen: (s: Selection) => void }) {
  const { started, folders } = useFolders();
  const today = now.toDateString();
  return (
    <ul className="home-list">
      {rows.map((r) => {
        const iso = r.at?.toISOString() ?? null;
        const folder = folders.find((f) => f.id === r.folder);
        return (
          <li key={r.key}>
            <button className="home-row home-open" onClick={() => onOpen(r.open)}>
              <span className="home-time mono">{r.at?.toDateString() === today ? shortTime(iso) : rowTime(iso, now)}</span>
              <span className="home-name" title={r.title}>{r.title}</span>
              <span className="home-length mono">{r.length}</span>
              {/* The square of the folder, with its name for a screen reader and under the pointer. */}
              {started && (
                <span className="home-folder" title={placeName(folders, r.folder)} aria-label={placeName(folders, r.folder)} role="img">
                  <Dot color={folder?.color} open={!folder} />
                </span>
              )}
              <span className={`home-state ${r.state}`}>
                {r.state === "processing" && <span className="spinner" aria-hidden />}
                {r.state === "processing" ? "Being processed" : r.state === "failed" ? "Couldn't process" : "Ready"}
              </span>
            </button>
          </li>
        );
      })}
    </ul>
  );
}

/** The meetings of today that the calendar still has, read when the page shows and then each
 * minute. */
function useToday(on: boolean): CalendarOffer[] {
  const [events, setEvents] = useState<CalendarOffer[]>([]);
  useEffect(() => {
    if (!on) {
      setEvents([]);
      return;
    }
    let live = true;
    const read = () => api.todayEvents().then((e) => live && setEvents(e)).catch(() => {});
    read();
    const t = window.setInterval(read, 60_000);
    window.addEventListener("focus", read);
    return () => {
      live = false;
      window.clearInterval(t);
      window.removeEventListener("focus", read);
    };
  }, [on]);
  return events;
}
