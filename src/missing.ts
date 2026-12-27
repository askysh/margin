// The parts of a finished meeting that were not recorded (D117): the line at the top of the
// meeting page, and the lines in the transcript at those places.
import type { MissingPart, Turn } from "./api";
import { tsSeconds } from "./meetingMarkdown";
import { clock } from "./util";

/** Parts of both sides that start and end this close are one part of both. */
const SAME = 2;
/** More parts than this make a line that nobody reads, so it gives the count. */
const LISTED = 3;

type Who = MissingPart["side"] | "both" | "maybe";
interface Gap { who: Who; from: number; to: number }

const SUBJECT: Record<Who, string> = { you: "Your side is", them: "The other side is", sound: "Sound is", both: "Both sides are", maybe: "The other side may be" };

function gaps(parts: MissingPart[]): Gap[] {
  const near = (a: MissingPart, b: MissingPart) => Math.abs(a.from_secs - b.from_secs) <= SAME && Math.abs(a.to_secs - b.to_secs) <= SAME;
  const them = parts.filter((p) => p.side === "them" && !p.maybe);
  const paired = new Set<MissingPart>();
  const out: Gap[] = [];
  for (const p of parts) {
    if (p.side === "them") continue;
    const twin = p.side === "you" ? them.find((t) => !paired.has(t) && near(p, t)) : undefined;
    if (twin) paired.add(twin);
    out.push({ who: twin ? "both" : p.side, from: p.from_secs, to: p.to_secs });
  }
  for (const t of them) if (!paired.has(t)) out.push({ who: "them", from: t.from_secs, to: t.to_secs });
  // Another output was recorded in this time, so nobody knows if the call is there.
  for (const p of parts) if (p.maybe) out.push({ who: "maybe", from: p.from_secs, to: p.to_secs });
  return out.sort((a, b) => a.from - b.from);
}

const span = (g: Gap) => `from ${clock(g.from)} to ${clock(g.to)}`;

function sentence(who: Who, list: Gap[]): string {
  if (list.length > LISTED) {
    const total = list.reduce((sum, g) => sum + g.to - g.from, 0);
    return `${SUBJECT[who]} missing in ${list.length} places, ${clock(total)} in all. The transcript shows where.`;
  }
  const spans = list.map(span);
  const joined = spans.length > 1 ? `${spans.slice(0, -1).join(", ")} and ${spans[spans.length - 1]}` : spans[0];
  return `${SUBJECT[who]} missing ${joined}.`;
}

/** The line at the top of the meeting page, or null when nothing is missing. */
export function missingLine(parts: MissingPart[]): string | null {
  const all = gaps(parts);
  if (!all.length) return null;
  const sides = [...new Set(all.map((g) => g.who))];
  return sides.map((who) => sentence(who, all.filter((g) => g.who === who))).join(" ");
}

/** The lines for the transcript, by the turn that each comes before. A part after the last
 * turn has the number of turns. */
export function missingRows(parts: MissingPart[], turns: Turn[]): Map<number, string[]> {
  const rows = new Map<number, string[]>();
  for (const gap of gaps(parts)) {
    const found = turns.findIndex((t) => tsSeconds(t.ts) >= gap.from);
    const at = found < 0 ? turns.length : found;
    rows.set(at, [...(rows.get(at) ?? []), sentence(gap.who, [gap])]);
  }
  return rows;
}
