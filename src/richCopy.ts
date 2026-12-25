// Copy puts two forms on the clipboard (DECISIONS.md D125): HTML, so a summary pastes well
// into mail, chat and documents, and the Markdown as plain text, for an editor that takes
// only text. The HTML is made here from the Markdown that Margin writes: headings, lists,
// checkboxes, links, quotes, code, bold and italic.

const escape = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

const INLINE = /(`[^`]+`|\[[^\]]+\]\([^)\s]+\)|\*\*[^*]+\*\*|__[^_]+__|(?<![\w*])\*[^*\s](?:[^*]*[^*\s])?\*(?![\w*])|(?<![\w_])_[^_\s](?:[^_]*[^_\s])?_(?![\w_]))/g;

/** One line of Markdown as HTML. The text is escaped, so nothing in a meeting becomes a tag. */
function inline(text: string): string {
  return text
    .split(INLINE)
    .map((part, i) => {
      if (i % 2 === 0) return escape(part);
      if (part.startsWith("`")) return `<code>${escape(part.slice(1, -1))}</code>`;
      const link = part.match(/^\[([^\]]+)\]\(([^)\s]+)\)$/);
      if (link) {
        // A path or another scheme would be a dead or a dangerous link in the other program.
        return /^(https?:\/\/|mailto:)/i.test(link[2]) ? `<a href="${escape(link[2])}">${inline(link[1])}</a>` : inline(link[1]);
      }
      if (part.startsWith("**") || part.startsWith("__")) return `<strong>${inline(part.slice(2, -2))}</strong>`;
      return `<em>${inline(part.slice(1, -1))}</em>`;
    })
    .join("");
}

const ITEM = /^(\s*)([-*+•]|\d+\.)\s+(.*)$/;
const HEADING = /^(#{1,6})\s+(.*)$/;

/** A list from `lines[i]` on, with the lists inside it. Answers the HTML and the next line. */
function list(lines: string[], i: number): [string, number] {
  const [, indent, marker] = ITEM.exec(lines[i])!;
  const ordered = /\d/.test(marker);
  const items: string[] = [];
  while (i < lines.length) {
    const m = ITEM.exec(lines[i]);
    if (!m || m[1].length < indent.length) break;
    if (m[1].length > indent.length) {
      const [inner, next] = list(lines, i);
      items[items.length - 1] += inner;
      i = next;
      continue;
    }
    if (/\d/.test(m[2]) !== ordered) break;
    // A checkbox input is dropped by mail and document programs, so it is a character.
    const task = /^\[( |x|X)\]\s+(.*)$/.exec(m[3]);
    items.push(task ? `${task[1] === " " ? "☐" : "☑"} ${inline(task[2])}` : inline(m[3]));
    i++;
  }
  const tag = ordered ? "ol" : "ul";
  return [`<${tag}>${items.map((item) => `<li>${item}</li>`).join("")}</${tag}>`, i];
}

export function markdownToHtml(markdown: string): string {
  const lines = markdown.replace(/\r/g, "").split("\n");
  const out: string[] = [];
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    if (!line.trim()) {
      i++;
    } else if (line.startsWith("```")) {
      const code: string[] = [];
      for (i++; i < lines.length && !lines[i].startsWith("```"); i++) code.push(lines[i]);
      i++;
      out.push(`<pre><code>${escape(code.join("\n"))}</code></pre>`);
    } else if (HEADING.test(line)) {
      const [, marks, text] = HEADING.exec(line)!;
      out.push(`<h${marks.length}>${inline(text)}</h${marks.length}>`);
      i++;
    } else if (ITEM.test(line)) {
      const [html, next] = list(lines, i);
      out.push(html);
      i = next;
    } else if (line.startsWith(">")) {
      const quote: string[] = [];
      while (i < lines.length && lines[i].startsWith(">")) quote.push(lines[i++].replace(/^>\s?/, ""));
      out.push(`<blockquote><p>${quote.map(inline).join("<br>")}</p></blockquote>`);
    } else {
      // Each line stays a line of its own: a transcript and typed notes are lists of lines.
      const para: string[] = [];
      while (i < lines.length && lines[i].trim() && !/^(```|>)/.test(lines[i]) && !HEADING.test(lines[i]) && !ITEM.test(lines[i])) para.push(lines[i++]);
      out.push(`<p>${para.map(inline).join("<br>")}</p>`);
    }
  }
  return `<meta charset="utf-8">${out.join("")}`;
}

/** Put the HTML and the Markdown on the clipboard. False when neither way works. */
export async function copyRich(markdown: string): Promise<boolean> {
  const html = markdownToHtml(markdown);
  try {
    await navigator.clipboard.write([
      new ClipboardItem({
        "text/html": new Blob([html], { type: "text/html" }),
        "text/plain": new Blob([markdown], { type: "text/plain" }),
      }),
    ]);
    return true;
  } catch {
    return copyByEvent(markdown, html);
  }
}

/** The older way, for a WebView with no `ClipboardItem`: fill the clipboard in the event of
 * a copy command. The command needs a selection, so a hidden box holds one. */
function copyByEvent(plain: string, html: string): boolean {
  const box = document.createElement("textarea");
  box.value = plain;
  box.style.position = "fixed";
  box.style.opacity = "0";
  document.body.appendChild(box);
  box.select();
  let set = false;
  const fill = (e: ClipboardEvent) => {
    e.clipboardData?.setData("text/html", html);
    e.clipboardData?.setData("text/plain", plain);
    e.preventDefault();
    set = !!e.clipboardData;
  };
  document.addEventListener("copy", fill, { once: true });
  const ran = document.execCommand("copy");
  document.removeEventListener("copy", fill);
  box.remove();
  return ran && set;
}
