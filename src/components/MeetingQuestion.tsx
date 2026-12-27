import { useState } from "react";
import type { MeetingChoice } from "../api";
import { questionText } from "../calendars";
import { eventTime } from "../times";
import { useFolders } from "./Folders";

interface Props {
  meetings: MeetingChoice[];
  /** The recording still runs. */
  live: boolean;
  onPick: (choice: MeetingChoice) => Promise<unknown>;
  onDismiss: () => void;
}

/** "Is this Weekly review?", after a start by hand (D118). With no click, nothing happens. */
export function MeetingQuestion({ meetings, live, onPick, onDismiss }: Props) {
  const [busy, setBusy] = useState(false);
  const hasFolders = useFolders().folders.length > 0;
  const pick = async (choice: MeetingChoice) => {
    setBusy(true);
    try {
      await onPick(choice);
    } finally {
      setBusy(false);
    }
  };
  const one = meetings.length === 1 ? meetings[0] : null;
  const text = one && questionText(one, live, hasFolders);
  return (
    <div className="meeting-question" role="group" aria-label="Which meeting is this?">
      <div className="mq-body">
        {one && text ? (
          <div className="mq-row">
            <span className="mq-text"><strong>{text.title}</strong> {text.rest}</span>
            <button className="btn btn-quiet btn-sm" disabled={busy} onClick={() => pick(one)}>Yes</button>
          </div>
        ) : (
          <>
            <span className="mq-text"><strong>Which meeting is this?</strong></span>
            {meetings.map((m) => (
              <div className="mq-row" key={m.id}>
                <span className="mq-choice">
                  <span className="mq-title" title={m.title}>{m.title}</span>
                  <span className="mq-where">{[eventTime(m.start), hasFolders && (m.folder?.name ?? "Not sorted")].filter(Boolean).join(" · ")}</span>
                </span>
                <button className="btn btn-quiet btn-sm" aria-label={`This one: ${m.title}`} disabled={busy} onClick={() => pick(m)}>This one</button>
              </div>
            ))}
          </>
        )}
      </div>
      <button className="icon-btn small" aria-label="Dismiss" title="Dismiss" disabled={busy} onClick={onDismiss}>×</button>
    </div>
  );
}
