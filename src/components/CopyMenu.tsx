import { useMenu } from "../menu";
import { copyRich } from "../richCopy";

export interface CopyChoice {
  label: string;
  hint: string;
  /** Toast text after copying, such as "Summary copied." */
  done: string;
  /** The Markdown. The clipboard also gets it as formatted text. */
  text: () => string;
}

/** "Copy ▾" in a meeting's action line: each choice puts formatted text on the clipboard, with
 * the Markdown as its plain form (D125). */
export function CopyMenu({ choices, notify }: { choices: CopyChoice[]; notify: (t: string, tone?: "info" | "error") => void }) {
  const [open, setOpen] = useMenu();
  if (choices.length === 0) return null;

  const copy = async (c: CopyChoice) => {
    setOpen(false);
    notify((await copyRich(c.text())) ? c.done : "Couldn't copy to the clipboard.", "info");
  };

  return (
    <div className="copy-wrap">
      <button
        className="btn btn-quiet btn-sm"
        aria-haspopup="menu"
        aria-expanded={open}
        title="Copy as formatted text. An editor that takes only text gets Markdown."
        onClick={(e) => { e.stopPropagation(); setOpen((o) => !o); }}
      >
        Copy
      </button>
      {open && (
        <div className="menu menu-left" role="menu" onClick={(e) => e.stopPropagation()}>
          {choices.map((c) => (
            <button key={c.label} role="menuitem" onClick={() => copy(c)}>
              <strong>{c.label}</strong>
              <span>{c.hint}</span>
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
