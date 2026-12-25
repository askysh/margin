import { useEffect, useState } from "react";
import { api, on, type CalendarOffer, type Job, type Kind, type MeetingSummary, type Settings } from "../api";
import type { FirstCopy } from "../added";
import type { Selection } from "../App";
import { homeList, type HomeRow } from "../home";
import { eventTime } from "../times";
import { rowTime, shortTime, tildify } from "../util";
import { placeName } from "../folders";
import { Dot, useFolders } from "./Folders";
import { HomeNotes, useHomeNotes } from "./HomeNotes";
import { Logo } from "./Logo";
import { DownloadProgress } from "./Models";
import { APP_NAME, TRAY } from "../platform";
import { useSlow } from "../useSlow";

interface Props {
  meetings: MeetingSummary[];
  /** The meetings folder was read. Before that, an empty list is not a new start. */
  read: boolean;
  jobs: Job[];
  settings: Settings;
  onSettings: (s: Settings) => void;
  /** A meeting is being made from kept audio. */
  onMade: (copy: FirstCopy) => void;
  notify: (t: string, tone?: "info" | "error") => void;
  onStart: (k: Kind, offer?: CalendarOffer) => void;
  /** The meetings that the banner offers now. */
  offers: CalendarOffer[];
  onOpen: (s: Selection) => void;
  onAdd: () => void;
  busy: boolean;
}

/** How many events of the rest of the day show. */
const EVENTS = 3;

/** The start page: what you need today (D123). With no meeting yet, it says what Margin does. */
export function Home({ meetings, read: listRead, jobs, settings, onSettings, onMade, notify, onStart, offers, onAdd, onOpen, busy }: Props) {
  // The banner above has Record call for these. One meeting shows once.
  const events = useToday().filter((e) => !offers.some((o) => o.title === e.title && o.start === e.start));
  const { folders } = useFolders();
  const { notes, read } = useHomeNotes(JSON.stringify([settings.output_dir, meetings.length, jobs.map((j) => [j.id, j.state]), folders]));
  // With the meetings folder gone the list is empty too, and the meetings are not lost.
  const slow = useSlow(!listRead);
  const first = listRead && meetings.length === 0 && jobs.length === 0 && !notes?.folder_gone;
  const now = new Date();
  const list = homeList(meetings, jobs, now);

  return (
    <div className="page page-home">
      <div className="home-inner">
        {notes && <HomeNotes notes={notes} read={read} settings={settings} onSettings={onSettings} onMade={onMade} notify={notify} busy={busy} />}
        {first ? (
          <>
            <div className="home-logo"><Logo size={48} /></div>
            <h1 className="home-title">Your first meeting starts here.</h1>
            <p className="home-body">
              Start recording when the meeting begins and type notes in your own words. {APP_NAME} writes the transcript,
              tells speakers apart and saves everything to <span className="path">{tildify(settings.output_dir)}</span>.
            </p>
          </>
        ) : (
          <h1 className="home-title home-today">{new Intl.DateTimeFormat(undefined, { weekday: "long", day: "numeric", month: "long" }).format(now)}</h1>
        )}
        <DownloadProgress compact hideWhenReady pendingNote="Recording starts working when the speech models are downloaded." />
        {first ? (
          <>
            <div className="home-choices">
              <button className="choice" onClick={() => onStart("call")} disabled={busy}>
                <span className="choice-title">Record a call</span>
                <span className="choice-body">
                  Zoom, Meet, Teams, or any app. Captures your mic and the other people.
                </span>
              </button>
              <button className="choice" onClick={() => onStart("in-person")} disabled={busy}>
                <span className="choice-title">Record in person</span>
                <span className="choice-body">Mic only, for a meeting around a table.</span>
              </button>
            </div>
            <p className="quiet-note">
              Recorded something already? <button className="link-btn" onClick={onAdd} disabled={busy}>Add a recording</button> or drop the file here.
            </p>
            <p className="quiet-note">You can also start and stop from the {TRAY}.</p>
          </>
        ) : (
          <div className="home-record">
            <button className="btn btn-primary" onClick={() => onStart("call")} disabled={busy} title="Your mic and the other people on the call">
              Record a call
            </button>
            <button className="btn btn-quiet" onClick={() => onStart("in-person")} disabled={busy} title="Mic only, for a meeting around a table">
              Record in person
            </button>
            <button className="link-btn" onClick={onAdd} disabled={busy} title="An audio file from this computer. You can also drop it on the window.">
              Add a recording
            </button>
          </div>
        )}

        {events.length > 0 && (
          <section className="home-section" aria-label="Next on your calendar">
            <h2 className="eyebrow">Next on your calendar</h2>
            <ul className="home-list">
              {events.slice(0, EVENTS).map((e) => (
                <li key={e.id} className="home-row home-event">
                  <span className="home-time mono">{eventTime(e.start)}</span>
                  <span className="home-name" title={e.title}>{e.title}</span>
                  {e.start === events[0].start && (
                    <button className="btn btn-quiet btn-sm" onClick={() => onStart("call", e)} disabled={busy} aria-label={`Record call: ${e.title}`}>Record call</button>
                  )}
                </li>
              ))}
            </ul>
          </section>
        )}

        {!first && (
          <section className="home-section" aria-label="Today">
            <h2 className="eyebrow">Today</h2>
            {list.today.length > 0 && <Rows rows={list.today} now={now} onOpen={onOpen} />}
            {list.today.length === 0 && listRead && <p className="home-calm">No meetings recorded yet today.</p>}
            {/* Files in iCloud or OneDrive can take a while. */}
            {slow && <p className="home-calm" role="status">Reading your meetings…</p>}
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

/** The meetings of today that the calendars still have, read when the page shows, when a
 * calendar changes, and each minute. None while the calendars are off, and none when a calendar
 * gave no whole answer. */
function useToday(): CalendarOffer[] {
  const [events, setEvents] = useState<CalendarOffer[]>([]);
  useEffect(() => {
    let live = true;
    const read = () => api.todayEvents().then((e) => live && setEvents(e)).catch(() => {});
    read();
    const t = window.setInterval(read, 60_000);
    window.addEventListener("focus", read);
    const changed = on("calendars", read);
    return () => {
      changed.then((off) => off());
      live = false;
      window.clearInterval(t);
      window.removeEventListener("focus", read);
    };
  }, []);
  return events;
}
