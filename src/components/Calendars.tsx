import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import { ask } from "@tauri-apps/plugin-dialog";
import { api, errorText, on, type CalendarSource, type CalendarState } from "../api";
import { folderChoice, sourceLine } from "../calendars";
import { APP_NAME, DEVICE } from "../platform";
import { useFolders } from "./Folders";
import { Card, SectionHead, ToggleRow } from "./SettingsRows";
import type { SettingsView } from "./Settings";

type Note = (text: string, tone?: "info" | "error") => void;

/** The calendars as the backend has them. Opening the page asks every provider again. */
function useCalendars() {
  const [state, setState] = useState<CalendarState | null>(null);
  useEffect(() => {
    api.refreshCalendars().then(setState).catch(() => {});
    const stop = on<CalendarState>("calendars", setState);
    return () => { stop.then((f) => f()); };
  }, []);
  return [state, setState] as const;
}

/** The time in seconds, for "Updated 5 minutes ago". */
function useNow() {
  const [now, setNow] = useState(() => Date.now() / 1000);
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now() / 1000), 20_000);
    return () => window.clearInterval(timer);
  }, []);
  return now;
}

/** Settings → Calendar. */
export function CalendarSection({ notify }: SettingsView) {
  const [state, setState] = useCalendars();
  const [error, setError] = useState<string | null>(null);
  const { folders } = useFolders();
  if (!state) return <SectionHead title="Calendar" />;
  const setOn = (on: boolean) => {
    setError(null);
    api.setCalendarOn(on).then(setState).catch((e) => setError(errorText(e)));
  };
  return (
    <>
      <SectionHead title="Calendar" about={`${APP_NAME} offers to record when a meeting starts, with the title filled in.`} />
      <Card>
        <ToggleRow title="Start notes from my calendar" help={`A small message names the meeting and offers to record. ${APP_NAME} never records by itself.`} checked={state.on} onChange={setOn} />
      </Card>
      {error && <p className="set-error" role="alert">{error}</p>}
      {state.on && (
        <>
          <Sources state={state} setState={setState} notify={notify} />
          <AddCalendar state={state} setState={setState} />
          <p className="set-note">
            {folders.length > 0 && <>“Put meetings in” decides which Claude account can read a meeting. When there is a doubt, the meeting stays in Not sorted. </>}
            {APP_NAME} asks your calendar directly and keeps the next 7 days on this {DEVICE}.
          </p>
        </>
      )}
    </>
  );
}

function Sources({ state, setState, notify }: { state: CalendarState; setState: (s: CalendarState) => void; notify: Note }) {
  const shown = state.sources.filter((s) => s.kind !== "system" || s.on);
  const now = useNow();
  if (shown.length === 0) return null;
  return (
    <Card title="Your calendars">
      <ul className="set-list" aria-label="Your calendars">
        {shown.map((s) => <SourceRow key={s.id} source={s} now={now} setState={setState} notify={notify} />)}
      </ul>
    </Card>
  );
}

function SourceRow({ source, now, setState, notify }: { source: CalendarSource; now: number; setState: (s: CalendarState) => void; notify: Note }) {
  const [error, setError] = useState<string | null>(null);
  const [pasting, setPasting] = useState(false);
  const signIn = useSignIn(setState, source.id);
  const run = (action: () => Promise<CalendarState>) => {
    setError(null);
    return action().then(setState).catch((e) => setError(errorText(e)));
  };
  const remove = async () => {
    const what = source.kind === "google" ? `${APP_NAME} deletes the key to this account and its events on this ${DEVICE}.` : `${APP_NAME} deletes the link and its events on this ${DEVICE}.`;
    const sure = await ask(`${what} Your recorded meetings stay.`, { title: `Remove ${source.label}?`, kind: "warning", okLabel: "Remove", cancelLabel: "Cancel" });
    if (!sure) return;
    await run(() => api.removeCalendarSource(source.id));
  };
  const problem = signIn.error ?? error ?? source.problem;
  return (
    <li className="cal-source">
      <div className="cal-head">
        <span className="set-row-text">
          <span className="set-row-title">{source.label}</span>
          <span className="set-help">{sourceLine(source, now)}</span>
          {source.kind === "google" && (
            <span className="set-help">
              Remove works on this {DEVICE} only. <button className="link-btn" onClick={() => { api.openGoogleConnections().catch((e) => notify(errorText(e), "error")); }}>End the access everywhere at Google</button>
            </span>
          )}
          {problem && <span className={`set-help${source.ended || error || signIn.error ? " cal-problem" : ""}`} role="status">{problem}</span>}
        </span>
        <span className="set-row-control">
          {source.fix === "sign-in" && (signIn.busy ? <Waiting signIn={signIn} /> : <button className="btn btn-quiet" onClick={signIn.start}>Sign in again</button>)}
          {source.fix === "paste" && !pasting && <button className="btn btn-quiet" onClick={() => setPasting(true)}>Paste a new link</button>}
          {source.fix === "allow" && <button className="btn btn-quiet" onClick={() => run(() => api.setSystemCalendars(true))}>Allow</button>}
          {source.kind === "system"
            ? <button className="link-btn" aria-label={`Turn off ${source.label}`} onClick={() => run(() => api.setSystemCalendars(false))}>Turn off</button>
            : <button className="link-btn" aria-label={`Remove ${source.label}`} onClick={remove}>Remove…</button>}
        </span>
      </div>
      {pasting && source.fix === "paste" && (
        <LinkForm submit="Use this link" onCancel={() => setPasting(false)} onAdd={(link) => api.replaceCalendarLink(source.id, link).then((s) => { setPasting(false); setState(s); })} />
      )}
      <CalendarRows source={source} run={run} />
    </li>
  );
}

/** The calendars of a source: a tick for each, and where its meetings go. */
function CalendarRows({ source, run }: { source: CalendarSource; run: (action: () => Promise<CalendarState>) => void }) {
  const { folders } = useFolders();
  // A link has one calendar with the name of the source, so only the folder is left to choose.
  const one = source.kind === "link";
  if (one && folders.length === 0) return null;
  return (
    <>
    {!one && folders.length > 0 && source.calendars.length > 0 && <span className="cal-caption" aria-hidden>Put meetings in</span>}
    <ul className="cal-list" aria-label={`Calendars of ${source.label}`}>
      {source.calendars.map((c) => {
        const set = (on: boolean, folder: string) => run(() => api.setCalendar(source.id, c.id, on, folder));
        const name = one ? source.label : c.name;
        return (
          <li key={c.id}>
            {one ? <span className="cal-name cal-quiet">Put meetings in</span> : (
              <label className="cal-name">
                <input type="checkbox" checked={c.on} onChange={(e) => set(e.target.checked, c.folder)} />
                <span title={c.name}>{c.name}</span>
              </label>
            )}
            {folders.length > 0 && (
              <select className="field set-select cal-folder" aria-label={`Put meetings of ${name} in`} title="Put meetings in" value={folderChoice(c.folder, folders)} disabled={!c.on} onChange={(e) => set(c.on, e.target.value)}>
                <option value="invites">By who is invited</option>
                <option value="none">No folder</option>
                {folders.map((f) => <option key={f.id} value={`folder:${f.id}`}>{f.name}</option>)}
              </select>
            )}
          </li>
        );
      })}
    </ul>
    </>
  );
}

// ---------------------------------------------------------------- add one

/** The ways to add a calendar. Setup shows it too: there, the first calendar switches the
 * feature on, so `before` runs first. */
export function AddCalendar({ state, setState, before }: { state: CalendarState; setState: (s: CalendarState) => void; before?: () => Promise<unknown> }) {
  const [adding, setAdding] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const signIn = useSignIn(setState, null, before);
  const system = state.sources.find((s) => s.kind === "system");
  const addLink = async (link: string, name: string) => {
    await before?.();
    setState(await api.addCalendarLink(link, name));
    setAdding(false);
  };
  const setSystem = async (on: boolean) => {
    setError(null);
    try {
      await before?.();
      setState(await api.setSystemCalendars(on));
    } catch (e) {
      setError(errorText(e));
    }
  };
  return (
    <Card title={before ? undefined : "Add a calendar"}>
      {state.google && (
        <div className="set-row">
          <span className="set-row-text">
            <span className="set-row-title">Google account</span>
            <span className="set-help">{APP_NAME} can read your meetings and cannot change them. Titles and names go to Claude only for a meeting that you let Claude read.</span>
            {state.google_warns && <span className="set-help">Google shows a warning page first, because it has not checked {APP_NAME} yet.</span>}
            {signIn.busy && <span className="set-help" role="status">Finish in your browser. If your company blocks {APP_NAME}, add a calendar link.</span>}
            {signIn.error && <span className="set-help cal-problem" role="alert">{signIn.error}</span>}
          </span>
          <span className="set-row-control">
            {signIn.busy ? <Waiting signIn={signIn} /> : <button className="btn btn-quiet" onClick={signIn.start}>Add Google account</button>}
          </span>
        </div>
      )}
      <div>
        <div className="set-row">
          <span className="set-row-text">
            <span className="set-row-title">Calendar link</span>
            <span className="set-help">A private link from Google, Outlook or another calendar. You can add more than one.</span>
          </span>
          {!adding && <span className="set-row-control"><button className="btn btn-quiet" onClick={() => setAdding(true)}>Add a calendar link</button></span>}
        </div>
        {adding && <LinkForm submit="Add" named onCancel={() => setAdding(false)} onAdd={addLink} />}
      </div>
      {state.has_system && !system?.on && (
        <div className="set-row">
          <span className="set-row-text">
            <span className="set-row-title">Calendars on this Mac</span>
            <span className="set-help">macOS asks if {APP_NAME} may read them.</span>
            {error && <span className="set-help cal-problem" role="alert">{error}</span>}
          </span>
          <span className="set-row-control"><button className="btn btn-quiet" onClick={() => setSystem(true)}>Add from this Mac</button></span>
        </div>
      )}
    </Card>
  );
}

/** The link is a secret. It is in this form until the backend has it, and nowhere else. */
function LinkForm({ submit, named, onAdd, onCancel }: { submit: string; named?: boolean; onAdd: (link: string, name: string) => Promise<unknown>; onCancel: () => void }) {
  const [link, setLink] = useState("");
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const there = useRef(true);
  useEffect(() => () => { there.current = false; }, []);
  const add = async (e: FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      await onAdd(link, name);
    } catch (e) {
      if (there.current) setError(errorText(e));
    } finally {
      if (there.current) setBusy(false);
    }
  };
  // Enter adds the link. In setup, Enter in the window goes to the next step.
  return (
    <form className="cal-form" onSubmit={add} onKeyDown={(e) => { if (e.key === "Enter") e.stopPropagation(); if (e.key === "Escape") { e.stopPropagation(); e.preventDefault(); onCancel(); } }}>
      <ul className="cal-where">
        <li><strong>Google:</strong> Settings, your calendar, Integrate calendar, “Secret address in iCal format”.</li>
        <li><strong>Outlook:</strong> Settings, Calendar, Shared calendars, Publish a calendar, the ICS link.</li>
        <li>Some companies switch these links off. Whoever has the link can read your calendar.</li>
      </ul>
      <input className="field" aria-label="Calendar link" aria-invalid={error ? true : undefined} placeholder="https://…" value={link} autoFocus autoComplete="off" spellCheck={false} onChange={(e) => { setLink(e.target.value); setError(null); }} />
      {error && <span className="set-error" role="alert">{error}</span>}
      {named && <input className="field" aria-label="Name of the calendar" placeholder="Name, for example Work (optional)" value={name} autoComplete="off" onChange={(e) => setName(e.target.value)} />}
      <span className="cal-actions">
        <button type="submit" className="btn btn-primary" disabled={busy || !link.trim()}>{busy ? "Checking…" : submit}</button>
        <button type="button" className="btn btn-quiet" onClick={onCancel}>Cancel</button>
      </span>
    </form>
  );
}

/** One sign-in in the browser. `again` is the source that signs in again. */
function useSignIn(setState: (s: CalendarState) => void, again: string | null, before?: () => Promise<unknown>) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const waiting = useRef(false);
  const cancel = useCallback(() => { api.cancelSignIn().catch(() => {}); }, []);
  // Nobody waits any more when the page is gone.
  useEffect(() => () => { if (waiting.current) cancel(); }, [cancel]);
  const start = async () => {
    setBusy(true);
    setError(null);
    waiting.current = true;
    try {
      await before?.();
      setState(await api.googleSignIn(again));
    } catch (e) {
      setError(errorText(e));
    } finally {
      waiting.current = false;
      setBusy(false);
    }
  };
  return { busy, error, start, cancel };
}

function Waiting({ signIn }: { signIn: { cancel: () => void } }) {
  return <button className="btn btn-quiet" onClick={signIn.cancel}>Cancel</button>;
}

/** The calendar step of setup. Every part of it can be skipped. */
export function CalendarStep() {
  const [state, setState] = useCalendars();
  if (!state) return null;
  const added = state.sources.filter((s) => s.on);
  return (
    <div className="ob-calendar">
      {added.length > 0 && (
        <ul className="cal-added" aria-label="Your calendars">
          {added.map((s) => <li key={s.id}><strong>{s.label}</strong> is added.</li>)}
        </ul>
      )}
      <AddCalendar state={state} setState={setState} before={() => api.setCalendarOn(true)} />
      <p className="ob-hint">You can change this later in Settings, under Calendar.</p>
    </div>
  );
}
