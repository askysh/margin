import type { Job, MeetingDetail, SearchDates, SearchHit, SearchResponse, Speaker } from "./api";
import { useEffect, useRef } from "react";

export function clock(secs: number): string {
  const h = Math.floor(secs / 3600);
  const m = Math.floor((secs % 3600) / 60);
  const s = Math.floor(secs % 60);
  const mm = String(m).padStart(h ? 2 : 1, "0");
  return h ? `${h}:${mm}:${String(s).padStart(2, "0")}` : `${mm}:${String(s).padStart(2, "0")}`;
}

export function bytes(n: number): string {
  if (n >= 1e9) return `${(n / 1e9).toFixed(1)} GB`;
  if (n >= 1e6) return `${Math.round(n / 1e6)} MB`;
  if (n >= 1e3) return `${Math.round(n / 1e3)} KB`;
  return `${n} B`;
}

/** `path` with the home folder as `~`. The home comes from `home`, else the folder the app
 * learned with `learnHome`, else a guess from the path's shape. A recognizable shape wins over
 * the learned home, so the learned one never has to be right for a normal path. */
export function tildify(path: string, home?: string): string {
  const h = home ?? guessHome(path) ?? knownHome;
  if (!h || !path.startsWith(h)) return path;
  const rest = path.slice(h.length);
  // `/Users/username` only starts with `/Users/user`: it is another folder.
  return rest === "" || /^[\\/]/.test(rest) ? "~" + rest : path;
}

let knownHome: string | null = null;

/** The backend gives no home folder, but the default meetings folder is `<home>/Documents/Meetings`
 * on macOS (paths.rs `default_output_dir`). That is the only way to know a home whose path has no
 * recognizable shape, such as a sandbox HOME. Where the shape is recognizable, the shape stands:
 * Windows can move Documents into OneDrive, and then this would name the wrong folder. */
export function learnHome(defaultMeetingsDir: string): void {
  const m = guessHome(defaultMeetingsDir) ? null : defaultMeetingsDir.match(/^(.+?)[\\/]Documents[\\/]Meetings$/);
  knownHome = m ? m[1] : null;
}

function guessHome(path: string): string | null {
  const m = path.match(/^(\/Users\/[^/]+|\/home\/[^/]+|[A-Za-z]:\\Users\\[^\\]+)/);
  return m ? m[0] : null;
}

const dayFmt = new Intl.DateTimeFormat(undefined, { weekday: "short", day: "numeric", month: "short" });
const timeFmt = new Intl.DateTimeFormat(undefined, { hour: "numeric", minute: "2-digit" });

export function meetingDate(iso: string | null): string {
  if (!iso) return "";
  const d = new Date(iso);
  if (isNaN(d.getTime())) return "";
  return `${dayFmt.format(d)} · ${timeFmt.format(d)}`;
}

export function shortTime(iso: string | null): string {
  if (!iso) return "";
  const d = new Date(iso);
  return isNaN(d.getTime()) ? "" : timeFmt.format(d);
}

const weekdayFmt = new Intl.DateTimeFormat(undefined, { weekday: "short" });
const monthDayFmt = new Intl.DateTimeFormat(undefined, { day: "numeric", month: "short" });

/** When a meeting was, for its row in the list. The group label already says "Today" and
 * "Yesterday". Under "This week" and a month name the row must say which day. */
export function rowTime(iso: string | null, now = new Date()): string {
  const time = shortTime(iso);
  if (!iso || !time) return time;
  const label = groupLabel(iso, now);
  if (label === "Today" || label === "Yesterday") return time;
  return `${(label === "This week" ? weekdayFmt : monthDayFmt).format(new Date(iso))} · ${time}`;
}

/** Library groups, newest first: Today, Yesterday, This week, then month names. */
export function groupLabel(iso: string | null, now = new Date()): string {
  if (!iso) return "Undated";
  const d = new Date(iso);
  if (isNaN(d.getTime())) return "Undated";
  const startOf = (x: Date) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const days = Math.round((startOf(now) - startOf(d)) / 86_400_000);
  if (days <= 0) return "Today";
  if (days === 1) return "Yesterday";
  if (days < 7) return "This week";
  const sameYear = d.getFullYear() === now.getFullYear();
  return new Intl.DateTimeFormat(undefined, sameYear ? { month: "long" } : { month: "long", year: "numeric" }).format(d);
}

/** One line of text, for a title: a pasted line break becomes a space. */
export function singleLine(text: string): string {
  return text.replace(/\s*[\r\n]+\s*/g, " ");
}

/** Display name for each label of the file. The backend decides who is who and what each
 * person is called (people.rs, D106). */
export function speakerNames(speakers: Speaker[]): Map<string, string> {
  return new Map(speakers.flatMap((s) => s.labels.map((label) => [label, s.display] as const)));
}

/** The summary's `SPEAKER_2` as the name that the transcript shows for it. */
export function withNames(text: string, names: Map<string, string>): string {
  return text.replace(/\bSPEAKER_\d+\b/g, (label) => names.get(label) ?? label);
}

/** True when Margin shows two or more labels of the file as one person. */
export function hasJoined(m: MeetingDetail): boolean {
  return m.speakers.some((s) => s.labels.length > 1);
}

/** The meeting with one label for each person, so a line, its chip and its name agree. With
 * `everyLabel`, each label of the file stands alone under its own text: the user checks a
 * join there, and names one label to take it out of the join. */
export function bySpeaker(m: MeetingDetail, everyLabel: boolean): MeetingDetail {
  if (!everyLabel) {
    const person = new Map(m.speakers.flatMap((s) => s.labels.map((label) => [label, s.label] as const)));
    return { ...m, transcript: m.transcript.map((t) => ({ ...t, speaker: t.speaker && (person.get(t.speaker) ?? t.speaker) })) };
  }
  const turns = new Map<string, number>();
  for (const t of m.transcript) if (t.speaker) turns.set(t.speaker, (turns.get(t.speaker) ?? 0) + 1);
  const mine = new Set(m.speakers.flatMap((s) => (s.you ? s.labels : [])));
  const speakers = [...turns].map(([label, n]) => ({ label, labels: [label], name: isRawSpeaker(label) ? null : label, display: label, unsure: false, you: mine.has(label), place: null, turns: n }));
  return { ...m, speakers };
}

/** Labels core writes before anyone is named: diarized `SPEAKER_n`, `UNKNOWN`, or the capture
 * source (`MICROPHONE` = your mic, `SYSTEM` = the call) on call recordings. */
export function isRawSpeaker(label: string | null): boolean {
  return !!label && /^(SPEAKER_\d+|UNKNOWN|MICROPHONE|SYSTEM)$/.test(label);
}

/** Run `fn(value)` once `value` has been stable for `ms`. A change still pending when the
 * component unmounts is flushed, not dropped (switching meetings mid-sentence keeps it). */
export function useDebounced<T>(value: T, ms: number, fn: (v: T) => void) {
  const first = useRef(true);
  const fnRef = useRef(fn);
  fnRef.current = fn;
  const pending = useRef<{ value: T } | null>(null);
  useEffect(() => {
    if (first.current) {
      first.current = false;
      return;
    }
    pending.current = { value };
    const t = setTimeout(() => {
      pending.current = null;
      fnRef.current(value);
    }, ms);
    return () => clearTimeout(t);
  }, [value, ms]);
  useEffect(
    () => () => {
      if (pending.current) {
        const { value: v } = pending.current;
        pending.current = null;
        fnRef.current(v);
      }
    },
    [],
  );
}

/** Copy text. The async clipboard API isn't available in every WebView context, so fall
 * back to a hidden textarea and execCommand. */
export async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    const ta = document.createElement("textarea");
    ta.value = text;
    ta.style.position = "fixed";
    ta.style.opacity = "0";
    document.body.appendChild(ta);
    ta.select();
    const ok = document.execCommand("copy");
    ta.remove();
    return ok;
  }
}

/** Core has written the job's meeting file. It can open now, while speakers are still being
 * separated (DECISIONS.md D42). */
export function meetingFileReady(job: Job): job is Job & { output_path: string } {
  return !!job.output_path && ["transcript-only", "diarizing", "summarizing", "saving", "complete", "needs-review"].includes(job.state);
}

/** `current` with each key of a refused `patch` set back to its `base` value. A key that a
 * later change set to another value keeps that value. */
export function withoutPatch<T extends object>(current: T, patch: Partial<T>, base: T): T {
  const out = { ...current };
  for (const k of Object.keys(patch) as (keyof T)[]) {
    if (Object.is(out[k], patch[k])) out[k] = base[k];
  }
  return out;
}

/** The answer of `search_meetings` in one shape. An older backend answers with the bare list
 * of hits, and a missing or null `corrected` means that the query was used as typed. */
export function searchResponse(r: SearchHit[] | SearchResponse): { hits: SearchHit[]; corrected: string | null; dates?: SearchDates } {
  if (Array.isArray(r)) return { hits: r, corrected: null };
  return { hits: r.hits, corrected: r.corrected || null, dates: r.dates };
}

/** The last part of a path, with either separator: Windows paths have a backslash. */
export function fileName(path: string): string {
  return path.slice(Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\")) + 1);
}

/** Say something when `work` takes longer than a second. */
export async function saySlow<T>(work: Promise<T>, say: () => void): Promise<T> {
  const timer = globalThis.setTimeout(say, 1000);
  try {
    return await work;
  } finally {
    globalThis.clearTimeout(timer);
  }
}
