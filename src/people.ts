// The people line of a meeting. The calendar gives an attendee's name, or only the email
// address when it has no name. The line shows a readable name, and the address stays for
// the tooltip. The file keeps what the calendar gave. Pure, so `bun test` covers it.
//
// This file is about the attendees of a meeting. `src-tauri/src/people.rs` is about another
// thing: who is who in a transcript (D106).
import type { Speaker } from "./api";

const NAMED_ADDRESS = /^"?(.*?)"?\s*<\s*(?:mailto:)?([^<>\s]+@[^<>\s]+)\s*>$/i;
const ADDRESS = /^(?:mailto:)?([^<>\s@]+@[^<>\s@]+)$/i;

/** The email address in an attendee, or null when the attendee is only a name. */
export function personAddress(raw: string): string | null {
  const s = raw.trim();
  return NAMED_ADDRESS.exec(s)?.[2] ?? ADDRESS.exec(s)?.[1] ?? null;
}

/** "Daniel Okafor" from "Daniel Okafor", "Daniel Okafor <daniel@example.com>" or
 * "daniel.okafor+cal@example.com". An address with no letters before the @ stays whole. */
export function personName(raw: string): string {
  const s = raw.trim();
  const given = NAMED_ADDRESS.exec(s)?.[1].trim();
  if (given) return given;
  const address = personAddress(s);
  if (!address) return s;
  const words = localPart(address)
    .split(/[._-]+/)
    // "d.okafor2": the number only makes the address unique.
    .map((w) => w.replace(/(\p{L})\d+$/u, "$1"))
    .filter((w) => /\p{L}/u.test(w));
  if (words.length === 0) return address;
  return words.map((w) => w.replace(/(^|['’])(\p{L})/gu, (_, before, letter) => before + letter.toUpperCase())).join(" ");
}

/** Is this attendee the person in Settings → Name in transcripts? An address counts when it
 * has every word of a full name, or is exactly the name. One word of it is not enough:
 * another person can have the same first name. */
export function isYou(raw: string, userName: string): boolean {
  const words = userName.trim().toLowerCase().split(/\s+/).map(letters).filter(Boolean);
  if (words.length === 0) return false;
  if (letters(personName(raw).toLowerCase()) === words.join("")) return true;
  const address = personAddress(raw);
  if (!address || words.length < 2 || words.some((w) => w.length < 3)) return false;
  const local = letters(localPart(address).toLowerCase());
  return words.every((w) => local.includes(w));
}

/** The same attendee, or one name as a plain name and as an address. Two addresses are two
 * people, even when they give one name. */
export function samePerson(a: string, b: string): boolean {
  if (a.trim().toLowerCase() === b.trim().toLowerCase()) return true;
  if (!personAddress(a) === !personAddress(b)) return false;
  return personName(a).toLowerCase() === personName(b).toLowerCase();
}

export interface Person {
  /** As in the file. The people filter searches for it. */
  raw: string;
  /** What the line shows. */
  name: string;
  address: string | null;
}

/** The attendees in file order, each person once, with you at the end as "You". */
export function meetingPeople(attendees: string[], userName: string): Person[] {
  const others: Person[] = [];
  let you: Person | null = null;
  for (const raw of attendees) {
    if (!raw.trim()) continue;
    if (isYou(raw, userName)) {
      you ??= { raw, name: "You", address: personAddress(raw) };
      continue;
    }
    const known = others.find((p) => samePerson(p.raw, raw));
    if (known) known.address ??= personAddress(raw);
    else others.push({ raw, name: personName(raw), address: personAddress(raw) });
  }
  return you ? [...others, you] : others;
}

/** How many names a long list shows before "+7 more". */
export const PEOPLE_SHOWN = 5;

/** Splits a long list. "+1 more" would take the room of the name it hides, so it never shows. */
export function foldPeople(people: Person[], open: boolean): { shown: Person[]; hidden: number } {
  if (open || people.length <= PEOPLE_SHOWN + 1) return { shown: people, hidden: 0 };
  return { shown: people.slice(0, PEOPLE_SHOWN), hidden: people.length - PEOPLE_SHOWN };
}

/** The names that a rename of `renaming` offers as one click: the people of the meeting who
 * no speaker has yet. Margin chooses none of them (DECISIONS.md D112). */
export function renameChoices(attendees: string[], userName: string, speakers: Speaker[], renaming: Speaker): string[] {
  const fold = (s: string) => s.trim().toLowerCase().replace(/\s+/g, " ");
  const used = new Set(speakers.flatMap((s) => (s.name ? [fold(s.name)] : [])));
  // Your own name is for your own lines, and for a meeting where no speaker is you yet.
  const youElsewhere = !renaming.you && speakers.some((s) => s.you);
  const names = new Map<string, string>();
  for (const p of meetingPeople(attendees, userName)) {
    const you = p.name === "You";
    if (you && youElsewhere) continue;
    const name = you ? userName.trim() : p.name;
    // An address with no name in it is not a name to write into a transcript.
    if (!personAddress(name) && !used.has(fold(name))) names.set(fold(name), name);
  }
  return [...names.values()];
}

function localPart(address: string): string {
  return address.slice(0, address.lastIndexOf("@")).replace(/\+.*$/, "");
}

/** Letters and their marks only, so "o'chen" and "ochen" compare equal, and Hindi vowels stay. */
function letters(s: string): string {
  return s.replace(/[^\p{L}\p{M}]/gu, "");
}
