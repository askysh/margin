import type { Folder, MeetingSummary, MovedMeeting, MoveReport } from "./api";
import { APP_NAME } from "./platform";

/** Where the sidebar looks: every meeting, Not sorted (""), "hidden", or a folder's id. */
export type Place = string;
export const ALL: Place = "all";
export const NOT_SORTED: Place = "";
export const HIDDEN: Place = "hidden";

/** The same list as `COLORS` in folders.rs. Each one has a `--folder-<name>` in tokens.css. */
export const COLORS = ["clay", "blue", "green", "plum", "gold", "slate"] as const;

export const colorVar = (color: string) => `var(--folder-${color}, var(--pencil))`;

/** The name that a place has in the window. */
export function placeName(folders: Folder[], place: Place): string {
  if (place === ALL) return "All meetings";
  if (place === HIDDEN) return "Hidden";
  return folders.find((f) => f.id === place)?.name ?? "Not sorted";
}

/** A hidden meeting shows in Hidden only. */
export function inPlace(m: MeetingSummary, place: Place): boolean {
  return place === ALL ? m.folder !== HIDDEN : m.folder === place;
}

/** Does the home page of `place` show what is in `folder`? All meetings leaves out Hidden and
 * the folders whose switch is off (D140). A folder that is gone counts as Not sorted, as in
 * `placeName`. */
export function onHomeOf(place: Place, folder: string, folders: Folder[]): boolean {
  const own = folders.find((f) => f.id === folder);
  if (place === ALL) return folder !== HIDDEN && (own?.on_home ?? true);
  return place === (own || folder === HIDDEN ? folder : NOT_SORTED);
}

export function counts(meetings: MeetingSummary[]): Map<Place, number> {
  const out = new Map<Place, number>([[ALL, 0]]);
  for (const m of meetings) {
    out.set(m.folder, (out.get(m.folder) ?? 0) + 1);
    if (m.folder !== HIDDEN) out.set(ALL, (out.get(ALL) ?? 0) + 1);
  }
  return out;
}

/** The first colour that no folder has yet. */
export function freeColor(folders: Folder[]): string {
  return COLORS.find((c) => !folders.some((f) => f.color === c)) ?? COLORS[folders.length % COLORS.length];
}

/** What the text field for rules holds: addresses and domains between commas, spaces or lines. */
export function parseRules(text: string): string[] {
  return [...new Set(text.split(/[\s,;]+/).map((r) => r.trim().toLowerCase()).filter(Boolean).map((r) => (r.includes("@") ? r : `@${r}`)))];
}

/** A place with no meeting, in the list and on its home page. */
export const emptyText = (place: Place): string => (place === HIDDEN ? "No hidden meetings." : place === NOT_SORTED ? "Every meeting is in a folder." : "No meetings in this folder yet.");

const meetingsText = (n: number) => (n === 1 ? "1 meeting" : `${n} meetings`);

/** One line about a move, for the message with Undo. One meeting shows its title, because
 * the message stays when the user opens another meeting. */
export function moveText(report: MoveReport, name: string, title?: string): string {
  const parts: string[] = [];
  if (report.moved.length > 0) parts.push(`${report.moved.length === 1 ? (title ? `Moved “${title}”` : "Moved") : `Moved ${meetingsText(report.moved.length)}`} to ${name}.`);
  if (report.waiting > 0) parts.push(`${meetingsText(report.waiting)} will move to ${name} when ${APP_NAME} is done with ${report.waiting === 1 ? "it" : "them"}.`);
  if (report.failed.length > 0) parts.push(report.failed.length === 1 ? report.failed[0].error : `${meetingsText(report.failed.length)} stayed. ${report.failed[0].error}`);
  return parts.join(" ");
}

/** How far a long move is. */
export interface MoveProgress { done: number; total: number }
export const progressText = ({ done, total }: MoveProgress): string => `Moving meetings: ${done} of ${total}…`;

/** Is the message about these moves still true after a meeting moved from `from` to `to`? The
 * event of a move can come after its report, so the move that the message tells is no news. */
export const stillTrue = (moved: MovedMeeting[], from: string, to: string): boolean => !moved.some((m) => m.path === from && m.path !== to);

/** The folder that Ask starts with: the one in the sidebar, else the one of the open
 * meeting, else the first. Only folders with a Claude account count. */
export function askFolder(folders: Folder[], place: Place, meetingFolder: string | null): string | null {
  const open = folders.filter((f) => f.claude);
  const has = (id: string | null) => open.some((f) => f.id === id);
  if (has(place)) return place;
  if (has(meetingFolder)) return meetingFolder;
  return open[0]?.id ?? null;
}

/** The rows picked in the list, and the row that a range starts from. */
export interface Picks {
  paths: string[];
  anchor: string | null;
}
export const NO_PICKS: Picks = { paths: [], anchor: null };

/** ⌘-click or Ctrl-click: one row more, or one less. The open meeting counts as the first
 * pick, as in a mail list. */
export function togglePick(picks: Picks, path: string, openPath: string | null): Picks {
  const start = picks.paths.length === 0 && openPath && openPath !== path ? [openPath] : picks.paths;
  return { paths: start.includes(path) ? start.filter((p) => p !== path) : [...start, path], anchor: path };
}

/** Shift-click or Shift+Arrow: every row between the anchor and this one. */
export function rangePick(picks: Picks, order: string[], path: string, openPath: string | null): Picks {
  const anchor = [picks.anchor, openPath, path].find((p) => !!p && order.includes(p)) ?? path;
  const [a, b] = [order.indexOf(anchor), order.indexOf(path)].sort((x, y) => x - y);
  return { paths: order.slice(Math.max(a, 0), b + 1), anchor };
}

/** The rows that a drag or the menu on `path` acts on: all the picks when it is one of them. */
export function actOn(picks: Picks, path: string): string[] {
  return picks.paths.includes(path) ? picks.paths : [path];
}

/** What the user reads once, when the first folder or the first hidden meeting is made. */
export const FIRST_FOLDER_TEXT =
  "From now on, a folder decides which Claude account can read its meetings. Meetings that are in no folder, and hidden ones, get no Claude summary, and Ask cannot read them. To keep Claude for your meetings, put them in a folder and choose your account there. Nothing is moved or deleted now.";
