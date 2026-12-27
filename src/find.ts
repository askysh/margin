// A click on a search result opens the meeting at the matching line (DECISIONS.md D121). The
// backend gives the line as the file has it. The page shows that line with no Markdown marks,
// so these find it again. `showLine` scrolls there and marks it for a moment. It never changes
// a text, and never moves the caret.

/** `At` of library.rs. */
export interface SearchAt {
  section: string;
  /** In the transcript, the number of the line, from 0. */
  turn?: number;
  line: string;
}

/** A place to show, with a number so that the same place can be asked for again. */
export type Find = SearchAt & { n: number };

/** A line of the file as the page reads it, in lower case with single spaces. */
export function plainText(line: string): string {
  return line
    .replace(/^\s*(?:#{1,6}\s+|>\s?|(?:[-*+]|\d+\.)\s+(?:\[[ xX]\]\s+)?)/, "")
    .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
    .replace(/\*\*|`/g, "")
    .replace(/(^|\W)[*_]([^*_]+)[*_](?=\W|$)/g, "$1$2")
    .replace(/\s+/g, " ")
    .trim()
    .toLowerCase();
}

/** Which of `blocks` (the text of each part of the page, in order) holds `line`. The smallest
 * one that has all of it, else the longest one that the line has all of: an action item shows
 * its owner apart from its text. -1 when none. */
export function bestBlock(line: string, blocks: string[]): number {
  const want = plainText(line);
  if (!want) return -1;
  const texts = blocks.map((b) => b.replace(/\s+/g, " ").trim().toLowerCase());
  let best = -1;
  texts.forEach((t, i) => {
    if (t.includes(want) && (best < 0 || t.length < texts[best].length)) best = i;
  });
  if (best >= 0) return best;
  // Not a few letters, such as a button or a number, which many lines have.
  texts.forEach((t, i) => {
    if (t.length >= 6 && want.includes(t) && (best < 0 || t.length > texts[best].length)) best = i;
  });
  return best;
}

/** Where the line starts and ends in the notes, or null. The notes of the window can differ
 * from the file a little, so the plain text decides when no line is the same. */
export function noteLine(notes: string, line: string): { from: number; to: number } | null {
  let from = 0;
  let loose: { from: number; to: number } | null = null;
  const want = plainText(line);
  for (const text of notes.split("\n")) {
    const to = from + text.length;
    if (text.trimEnd() === line) return { from, to };
    if (!loose && want && plainText(text).includes(want)) loose = { from, to };
    from = to + 1;
  }
  return loose;
}

/** How long a found line stays marked. */
export const FOUND_MS = 2400;

/** Scroll `page` (the meeting page) to the place, and mark it. False when the page has no
 * such line, for example after the file changed. */
export function showLine(page: HTMLElement, find: SearchAt, names: (text: string) => string): boolean {
  // One mark at a time: the one of the search before goes.
  page.querySelector(".found-band")?.remove();
  page.querySelectorAll(".found").forEach((el) => el.classList.remove("found"));
  if (find.section === "Transcript") {
    const turn = find.turn === undefined ? undefined : page.querySelectorAll<HTMLElement>(".transcript-col .turn")[find.turn];
    if (turn) return mark(turn);
    // A Note shows its words in paragraphs, with no lines (D108).
    const parts = [...page.querySelectorAll<HTMLElement>(".note-text p")];
    const part = parts[bestBlock(find.line.replace(/^\s*\[[^\]]*\]\s*/, ""), parts.map((p) => p.textContent ?? ""))];
    return part ? mark(part) : false;
  }
  if (find.section === "Notes") return showNote(page, find.line);
  const sections = [...page.querySelectorAll<HTMLElement>(".notes-col [data-section]")];
  const own = sections.filter((s) => s.dataset.section === find.section);
  const scope = own.length > 0 ? own : sections;
  const blocks = scope.flatMap((s) => [...s.querySelectorAll<HTMLElement>("li, p, blockquote, h4, h2")]);
  const i = bestBlock(names(find.line), blocks.map((b) => b.textContent ?? ""));
  const block = blocks[i] ?? own[0];
  return block ? mark(block) : false;
}

function mark(el: HTMLElement): true {
  el.scrollIntoView({ block: "center" });
  el.classList.remove("found");
  // A new start of the animation needs one layout between.
  void el.offsetWidth;
  el.classList.add("found");
  window.setTimeout(() => el.classList.remove("found"), FOUND_MS);
  return true;
}

/** The notes are one text box, so the mark is a band behind the text. A hidden copy of the
 * box, with the same width and type, says how far down the line is. */
function showNote(page: HTMLElement, line: string): boolean {
  const box = page.querySelector<HTMLTextAreaElement>(".your-notes textarea.notes");
  const at = box && noteLine(box.value, line);
  if (!box || !at) return false;
  const style = getComputedStyle(box);
  const copy = document.createElement("div");
  for (const name of ["font-family", "font-size", "font-weight", "font-variation-settings", "letter-spacing", "line-height", "padding-top", "padding-right", "padding-bottom", "padding-left", "border-top-width", "border-left-width", "border-right-width", "box-sizing", "tab-size", "word-break"]) {
    copy.style.setProperty(name, style.getPropertyValue(name));
  }
  Object.assign(copy.style, { position: "absolute", visibility: "hidden", whiteSpace: "pre-wrap", overflowWrap: "break-word", width: `${box.offsetWidth}px`, top: "0", left: "0" });
  const own = document.createElement("span");
  own.textContent = box.value.slice(at.from, at.to) || " ";
  copy.append(box.value.slice(0, at.from), own);
  const holder = box.parentElement!;
  holder.append(copy);
  const top = box.offsetTop + own.offsetTop;
  const height = own.offsetHeight;
  copy.remove();
  const band = document.createElement("div");
  band.className = "found found-band";
  band.setAttribute("aria-hidden", "true");
  Object.assign(band.style, { top: `${top}px`, height: `${height}px` });
  holder.append(band);
  band.scrollIntoView({ block: "center" });
  window.setTimeout(() => band.remove(), FOUND_MS);
  return true;
}
