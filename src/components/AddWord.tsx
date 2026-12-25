import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { api, errorText } from "../api";
import { withWord, wordFrom } from "../words";
import { keepFocusIn } from "./ResetDialog";
import { APP_NAME, keys } from "../platform";

/** The small button under a selection in the transcript. It gives the selected word, and it
 * remembers it for the menu, which takes the selection away (D128). */
export function SelectionButton({ column, last, onAdd }: {
  column: RefObject<HTMLElement>;
  last: { current: string | null };
  onAdd: (word: string) => void;
}) {
  const [picked, setPicked] = useState<{ word: string; top: number; left: number } | null>(null);
  useEffect(() => {
    let frame = 0;
    const read = () => {
      const col = column.current;
      const selection = window.getSelection();
      // Both ends in the text of one line: not a name of a speaker, not a time.
      const turn = (node: Node | null) => (node instanceof Element ? node : node?.parentElement)?.closest(".turn-text");
      const text = col && selection && !selection.isCollapsed ? turn(selection.anchorNode) : null;
      const word = text && col!.contains(text) && turn(selection!.focusNode) === text ? wordFrom(selection!.toString()) : null;
      if (!word) return setPicked(null);
      last.current = word;
      const rect = selection!.getRangeAt(0).getBoundingClientRect();
      const box = col!.getBoundingClientRect();
      // Below the selection, inside the column, so it scrolls with the text.
      const left = Math.max(4, Math.min(rect.left - box.left, box.width - 200));
      setPicked({ word, top: rect.bottom - box.top + col!.scrollTop + 4, left });
    };
    const changed = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(read);
    };
    document.addEventListener("selectionchange", changed);
    return () => {
      cancelAnimationFrame(frame);
      document.removeEventListener("selectionchange", changed);
    };
  }, [column, last]);

  if (!picked) return null;
  return (
    <button
      className="btn btn-quiet btn-sm add-word-btn"
      style={{ top: picked.top, left: picked.left }}
      // The click must not take the selection away before it is read.
      onMouseDown={(e) => e.preventDefault()}
      onClick={() => onAdd(picked.word)}
    >
      Add to names and words
    </button>
  );
}

/** The list of Settings → Transcription, in a box, with the word in it and selected, so the
 * user types the right spelling over it. */
export function AddWord({ word, onClose, onSaved, notify }: {
  word: string | null;
  onClose: () => void;
  onSaved: (words: string[]) => void;
  notify: (t: string, tone?: "info" | "error") => void;
}) {
  const [start, setStart] = useState<ReturnType<typeof withWord> | null>(null);
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const box = useRef<HTMLTextAreaElement>(null);
  // The focus goes back where it was when the box closes.
  const opener = useRef(document.activeElement);

  useEffect(() => {
    api.vocabulary().then(
      (words) => {
        const next = withWord(words, word);
        setText(next.text);
        setStart(next);
      },
      (e) => {
        notify(errorText(e), "error");
        onClose();
      },
    );
    return () => {
      if (opener.current instanceof HTMLElement) opener.current.focus();
    };
  }, []);

  useLayoutEffect(() => {
    if (!start) return;
    box.current?.focus();
    box.current?.setSelectionRange(start.from, start.to);
  }, [start]);

  const save = async () => {
    if (!start || busy) return;
    setBusy(true);
    try {
      onSaved(await api.saveVocabulary(text.split("\n")));
      notify("Saved. It counts from your next meeting.");
      onClose();
    } catch (e) {
      notify(errorText(e), "error");
      setBusy(false);
    }
  };

  return (
    <div
      className="dialog-backdrop"
      onKeyDown={(e) => {
        if (e.key === "Tab") return keepFocusIn(e);
        if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) return void save();
        if (e.key !== "Escape" || busy) return;
        e.preventDefault();
        onClose();
      }}
    >
      <form className="dialog words-dialog" role="dialog" aria-modal="true" aria-labelledby="words-title" onSubmit={(e) => { e.preventDefault(); void save(); }}>
        <h1 id="words-title">Add to names and words</h1>
        <p>Type the right spelling. {APP_NAME} gives these words to the transcriber for your next meetings. It does not change this meeting.</p>
        <label className="field-label" htmlFor="words-list">Names and words to spell right</label>
        <textarea id="words-list" ref={box} className="field" rows={6} value={text} onChange={(e) => setText(e.target.value)} disabled={!start} spellCheck={false} aria-describedby="words-help" />
        <p className="folder-help" id="words-help">One per line. The transcriber takes at most 8 of them as hints, so keep the list short.</p>
        <div className="dialog-actions">
          <button type="button" className="btn btn-quiet" onClick={onClose} disabled={busy}>Cancel</button>
          <button type="submit" className="btn btn-primary" disabled={!start || busy} title={`Save (${keys("⌘Enter", "Ctrl+Enter")})`}>Save</button>
        </div>
      </form>
    </div>
  );
}
