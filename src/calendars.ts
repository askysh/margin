// The words of Settings → Calendar (D118). Pure, so `bun test` covers them.
import type { CalendarSource, MeetingChoice } from "./api";

/** "Updated 5 minutes ago". `updated` and `now` are seconds since 1970. */
export function updatedText(updated: number | null, now: number): string {
  if (updated === null) return "Not updated yet";
  const minutes = Math.floor(Math.max(0, now - updated) / 60);
  if (minutes < 1) return "Updated just now";
  if (minutes < 60) return `Updated ${count(minutes, "minute")} ago`;
  if (minutes < 24 * 60) return `Updated ${count(Math.floor(minutes / 60), "hour")} ago`;
  return `Updated ${count(Math.floor(minutes / (24 * 60)), "day")} ago`;
}

function count(n: number, what: string): string {
  return `${n} ${what}${n === 1 ? "" : "s"}`;
}

/** The line under the name of a source: where it is from, and when it was updated. */
export function sourceLine(source: Pick<CalendarSource, "kind" | "provider" | "updated">, now: number): string {
  if (source.kind === "system") return "Every calendar that you added in System Settings.";
  const from = source.kind === "google" ? "Google account" : source.provider === "Calendar link" ? "Link" : `${source.provider} link`;
  return `${from}. ${updatedText(source.updated, now)}.`;
}

/** "Put meetings in", as the select has it. A folder that is gone counts as no folder, as the
 * backend does (calendar/merge.rs). */
export function folderChoice(value: string, folders: { id: string }[]): string {
  if (!value.startsWith("folder:")) return value;
  return folders.some((f) => `folder:${f.id}` === value) ? value : "none";
}

/** The question about one meeting. A yes gives the title, the people and the folder, so the
 * sentence names the folder. */
export function questionText(m: Pick<MeetingChoice, "title" | "folder">, live: boolean, hasFolders: boolean): { title: string; rest: string } {
  const verb = live ? "Record it" : "Save it";
  const where = m.folder ? `, in ${m.folder.name}.` : hasFolders ? ". It stays in Not sorted." : ".";
  return { title: `Is this ${m.title}?`, rest: `${verb} as this meeting${where}` };
}

/** The offers of meetings that are not over. `now` is seconds since 1970. */
export function openOffers<T extends { end: number }>(offers: T[], now: number): T[] {
  return offers.filter((o) => o.end > now);
}
