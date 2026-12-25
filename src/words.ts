// A wrong word in the transcript can go to "Names and words to spell right" from where it is
// (DECISIONS.md D128). These decide what a selection is, and where the word stands in the list.

/** A selected piece of the transcript that can be a name or a word: one line, at most five
 * words, without the punctuation around it. Null for anything else. */
export function wordFrom(selected: string): string | null {
  if (selected.trim().includes("\n")) return null;
  const word = selected.replace(/\s+/g, " ").replace(/^[\s.,!?;:"'“”‘’()\[\]{}…।—–-]+|[\s.,!?;:"'“”‘’()\[\]{}…।—–-]+$/g, "");
  if (!word || word.length > 60 || word.split(" ").length > 5 || !/\p{L}/u.test(word)) return null;
  return word;
}

/** The list as the box shows it, with `word` in it, and where the word is, to select it. A
 * word that the list has already is not added twice. With no word, the caret is on a new
 * line at the end. */
export function withWord(words: string[], word: string | null): { text: string; from: number; to: number } {
  const have = word === null ? -1 : words.findIndex((w) => w.toLowerCase() === word.toLowerCase());
  const lines = have >= 0 ? words : [...words, word ?? ""];
  const at = have >= 0 ? have : lines.length - 1;
  const from = lines.slice(0, at).reduce((n, line) => n + line.length + 1, 0);
  return { text: lines.join("\n"), from, to: from + lines[at].length };
}
