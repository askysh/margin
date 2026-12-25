import { useEffect, useRef, useState, type FocusEvent, type KeyboardEvent } from "react";
import { singleLine } from "../util";
import { APP_NAME } from "../platform";

interface AreaProps {
  value: string;
  onChange: (t: string) => void;
  onBlur?: () => void;
  onKeyDown?: (e: KeyboardEvent<HTMLTextAreaElement>) => void;
  placeholder?: string;
  /** The tooltip. The full title goes above it while the title is cut. */
  hint?: string;
  disabled?: boolean;
}

/** A meeting title that you can edit in place. It wraps to two lines, and a longer one ends
 * in "…". While you edit, all of it shows. The text under the field gives the field its
 * height and draws the "…", which a text field cannot do. */
export function TitleArea({ value, onChange, onBlur, onKeyDown, placeholder, hint, disabled }: AreaProps) {
  const text = useRef<HTMLDivElement>(null);
  const [cut, setCut] = useState(false);
  return (
    <div
      className="title-field"
      title={[cut && value, hint].filter(Boolean).join("\n") || undefined}
      onMouseEnter={() => setCut(!!text.current && text.current.scrollHeight > text.current.clientHeight + 1)}
    >
      {/* The zero-width space keeps one line of height when the title is empty. */}
      <div className="title-shown" ref={text} aria-hidden>{value || "\u200b"}</div>
      <textarea
        className="title-input"
        rows={1}
        value={value}
        placeholder={placeholder}
        disabled={disabled}
        spellCheck={false}
        aria-label="Meeting title"
        onChange={(e) => onChange(singleLine(e.target.value))}
        onBlur={(e: FocusEvent<HTMLTextAreaElement>) => {
          e.currentTarget.scrollTop = 0;
          onBlur?.();
        }}
        onKeyDown={(e) => {
          // A title is one paragraph: Return never adds a line.
          if (e.key === "Enter" && !e.nativeEvent.isComposing) e.preventDefault();
          onKeyDown?.(e);
        }}
      />
    </div>
  );
}

/** The title of a finished meeting. Return or leaving the field saves, and Escape undoes. */
export function TitleField({ value, onSave, disabled }: { value: string; onSave: (t: string) => void; disabled?: boolean }) {
  const [draft, setDraft] = useState(value);
  useEffect(() => setDraft(value), [value]);
  const commit = () => {
    const t = draft.trim();
    if (!t) setDraft(value);
    else if (t !== value) onSave(t);
  };
  return (
    <TitleArea
      value={draft}
      onChange={setDraft}
      onBlur={commit}
      onKeyDown={(e) => {
        if (e.nativeEvent.isComposing) return;
        if (e.key === "Enter") e.currentTarget.blur();
        if (e.key === "Escape") {
          const el = e.currentTarget;
          setDraft(value);
          requestAnimationFrame(() => el.blur());
        }
      }}
      hint={disabled ? `You can rename it when ${APP_NAME} is done with it` : "Click to rename this meeting"}
      disabled={disabled}
    />
  );
}
