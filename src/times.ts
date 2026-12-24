// Start, Stop and ready times as the app shows them (DECISIONS.md D58). A time that the
// job record does not have is left out. The app never shows a guessed time.
import type { JobTimes } from "./api";

/** The locale and time zone to format in. The app uses the Mac's. Tests set both. */
export interface Zone {
  locale?: string;
  timeZone?: string;
}

/** The clock time of a calendar event, in the style of the other times: "10:30 AM" from
 * "2026-11-27 10:30". Empty when the text has no time, so the banner shows the title alone. */
export function eventTime(start: string, zone: Zone = {}): string {
  const m = /^\d{4}-\d{2}-\d{2} (\d{2}):(\d{2})/.exec(start);
  if (!m) return "";
  // The text is already the local time, so it is formatted as it is, in no time zone.
  return formats({ locale: zone.locale, timeZone: "UTC" }).time(new Date(Date.UTC(2000, 0, 1, Number(m[1]), Number(m[2]))));
}

/** A length of time, in the style core writes durations: "2h 36m", "4m 12s", "48s". */
export function span(ms: number): string {
  const secs = Math.max(0, Math.round(ms / 1000));
  const h = Math.floor(secs / 3600);
  const m = Math.floor((secs % 3600) / 60);
  const s = secs % 60;
  if (h) return m ? `${h}h ${m}m` : `${h}h`;
  if (m) return s ? `${m}m ${s}s` : `${m}m`;
  return `${s}s`;
}

/** Seconds from a duration in the meeting file: "72m 4s", "1h 12m", "18s". Null when the
 * text is something else. */
export function durationSecs(text: string | null | undefined): number | null {
  const m = /^\s*(?:(\d+)\s*h)?\s*(?:(\d+)\s*m)?\s*(?:(\d+)\s*s)?\s*$/i.exec(text ?? "");
  if (!m || (!m[1] && !m[2] && !m[3])) return null;
  return Number(m[1] ?? 0) * 3600 + Number(m[2] ?? 0) * 60 + Number(m[3] ?? 0);
}

/** The days that a search took from its words (D116): "on Tue 15 Dec", "from 14 to 20 Dec",
 * "in December". The year shows only when it is not the year of `now`. */
export function daysText(from: string, to: string, now: Date, zone: Zone = {}): string {
  const day = (text: string) => new Date(`${text}T12:00:00Z`);
  const [a, b] = [day(from), day(to)];
  const locale = zone.locale;
  const year = a.getUTCFullYear() === now.getFullYear() && b.getUTCFullYear() === now.getFullYear() ? undefined : "numeric";
  const format = (options: Intl.DateTimeFormatOptions) => new Intl.DateTimeFormat(locale, { ...options, timeZone: "UTC" });
  if (from === to) return `on ${format({ weekday: "short", day: "numeric", month: "short", year }).format(a)}`;
  const wholeMonth = a.getUTCDate() === 1 && new Date(b.getTime() + 86_400_000).getUTCDate() === 1 && a.getUTCMonth() === b.getUTCMonth();
  if (wholeMonth) return `in ${format({ month: "long", year }).format(a)}`;
  const short = format({ day: "numeric", month: "short", year });
  return `from ${short.format(a)} to ${short.format(b)}`;
}

/** A meeting's duration as the app shows it. Core writes "72m 4s" for an hour and more. */
export function durationText(text: string | null | undefined): string {
  const secs = durationSecs(text);
  return secs === null ? text ?? "" : span(secs * 1000);
}

/** The length that the player shows. WebKit gives none until it has read the start of the
 * file, and gives 0 when the WAV header was never finished. The meeting file knows the
 * length then. */
export function playerSecs(media: number, known: number | null): number {
  return Number.isFinite(media) && media > 0 ? media : known ?? 0;
}

/** The parts of a meeting's "when", in order: the day, then the start time, or the start
 * and stop times. Empty when there is no date. */
export function whenParts(date: string | null, times: JobTimes | null, zone: Zone = {}): string[] {
  const start = parse(times?.recording_started_at) ?? parse(date);
  if (!start) return [];
  const f = formats(zone);
  const stop = after(start, parse(times?.recording_finished_at));
  if (!stop) return [f.day(start), f.time(start)];
  const sameDay = f.key(stop) === f.key(start);
  // A recording inside one minute: "10:37 AM", not "10:37 AM – 10:37 AM".
  if (sameDay && f.time(stop) === f.time(start)) return [f.day(start), f.time(start)];
  const end = sameDay ? f.time(stop) : `${f.day(stop)}, ${f.time(stop)}`;
  return [f.day(start), `${f.time(start)} – ${end}`];
}

/** "Ready at 3:00 PM · 2h 36m after Stop": when processing ended, and how long after Stop.
 * Null when the record has no Stop time or no ready time. */
export function readyText(times: JobTimes | null, zone: Zone = {}): string | null {
  const stop = parse(times?.recording_finished_at);
  const ready = after(stop, parse(times?.ready_at));
  if (!stop || !ready) return null;
  return `Ready at ${at(ready, stop, zone)} · ${span(ready.getTime() - stop.getTime())} after Stop`;
}

/** A meeting that got ready this short a time ago says so at the top. */
export const READY_NEWS_MS = 5 * 60_000;
/** So does a meeting that took longer than this after Stop (DECISIONS.md D112). */
export const LONG_WAIT_MS = 10 * 60_000;

/** Where the ready time shows: in the line at the top, or else in Details. */
export function readyNote(times: JobTimes | null, now: number, zone: Zone = {}): { line: string | null; detail: string | null } {
  const text = readyText(times, zone)?.replace(" · ", ", ");
  if (!text) return { line: null, detail: null };
  const ready = Date.parse(times!.ready_at!);
  const news = now - ready <= READY_NEWS_MS || ready - Date.parse(times!.recording_finished_at!) > LONG_WAIT_MS;
  return news ? { line: text, detail: null } : { line: null, detail: text.replace(/^Ready at /, "At ") };
}

/** "Stopped at 12:24 PM · 4m 12s ago", for a meeting that is still processing. */
export function stoppedText(stopped: string | null, now: number, zone: Zone = {}): string | null {
  const stop = parse(stopped);
  if (!stop) return null;
  return `Stopped at ${at(stop, new Date(now), zone)} · ${span(now - stop.getTime())} ago`;
}

/** The time alone, or the day and the time when `t` is not on the same day as `ref`. */
function at(t: Date, ref: Date, zone: Zone) {
  const f = formats(zone);
  return f.key(t) === f.key(ref) ? f.time(t) : `${f.day(t)}, ${f.time(t)}`;
}

function parse(iso: string | null | undefined): Date | null {
  if (!iso) return null;
  const d = new Date(iso);
  return isNaN(d.getTime()) ? null : d;
}

/** `t`, if it is not before `from`. A clock that went back gives no number at all. */
function after(from: Date | null, t: Date | null): Date | null {
  return from && t && t.getTime() >= from.getTime() ? t : null;
}

const cache = new Map<string, { day: (d: Date) => string; time: (d: Date) => string; key: (d: Date) => string }>();
function formats({ locale, timeZone }: Zone) {
  const id = `${locale ?? ""}|${timeZone ?? ""}`;
  let f = cache.get(id);
  if (!f) {
    const day = new Intl.DateTimeFormat(locale, { weekday: "short", day: "numeric", month: "short", timeZone });
    const time = new Intl.DateTimeFormat(locale, { hour: "numeric", minute: "2-digit", timeZone });
    // The calendar day, to compare two times in the same zone.
    const key = new Intl.DateTimeFormat("en-CA", { year: "numeric", month: "2-digit", day: "2-digit", timeZone });
    f = { day: (d) => day.format(d), time: (d) => time.format(d), key: (d) => key.format(d) };
    cache.set(id, f);
  }
  return f;
}
