import { memo, useEffect, useMemo, useRef, useState } from "react";
import { api, errorText, on, type LiveLine, type RecorderView, type RollingProgress, type Sides, type Tick } from "../api";
import { FINISHING, rollingNotice } from "../facts";
import { topLines } from "../topLines";
import { clock, useDebounced } from "../util";
import { isEditable, keyGoesToNotes } from "../notesFocus";
import { MeetingQuestion } from "./MeetingQuestion";
import { NotesEditor } from "./NotesEditor";
import { TitleArea } from "./TitleField";
import { SideSwitch, useOneColumn, type Side } from "./Compact";

interface Props {
  recorder: RecorderView;
  lines: LiveLine[];
  tick: Tick;
  /** False while Settings covers the notes. App keeps this view mounted underneath it. */
  active: boolean;
  /** Opens Settings on Recording, where the microphone is chosen. */
  onChangeMic: () => void;
  notify: (t: string, tone?: "info" | "error") => void;
}

/** The latest notes and title typed, newer than the last debounced save. Stop sends them,
 * so the last few words before Stop are never lost. */
export const liveDraft: { session: string | null; notes: string | null; title: string | null } = { session: null, notes: null, title: null };

/** The notepad during a meeting: your notes on the left and the live transcript on the
 * right. The rule between them is the recording light and level meter. A narrow window
 * shows one of the two, picked with a switch. */
export function LiveView({ recorder, lines, tick, active, notify, onChangeMic }: Props) {
  // The first tick comes after the snapshot, so a new view shows the snapshot until then.
  const ticked = tick.elapsed_secs > 0;
  const sides = ticked ? tick.sides : recorder.sides;
  const dead = ticked ? tick.capture_dead : recorder.capture_dead;
  // Coming back to the live view mid-recording: what you typed lives in liveDraft, which is
  // newer than the recorder snapshot App holds.
  const same = liveDraft.session === recorder.started_at;
  const [notes, setNotes] = useState(same && liveDraft.notes !== null ? liveDraft.notes : recorder.notes);
  const [title, setTitle] = useState(same && liveDraft.title !== null ? liveDraft.title : recorder.title ?? "");
  liveDraft.session = recorder.started_at;
  useDebounced(notes, 350, (v) => api.setDraftNotes(v));
  useDebounced(title, 350, (v) => api.setRecordingTitle(v));
  liveDraft.notes = notes;
  liveDraft.title = title;
  // The window can hide during the meeting (the recording chip, ⌘H, close). Save at once,
  // so a Stop from the chip or the menu bar gets the last words too.
  useEffect(() => {
    const flush = () => {
      if (document.visibilityState !== "hidden" || liveDraft.session !== recorder.started_at) return;
      if (liveDraft.notes !== null) api.setDraftNotes(liveDraft.notes).catch(() => {});
      if (liveDraft.title !== null) api.setRecordingTitle(liveDraft.title).catch(() => {});
    };
    document.addEventListener("visibilitychange", flush);
    const sub = on<null>("shrink-to-chip", () => {
      if (liveDraft.session !== recorder.started_at) return;
      if (liveDraft.notes !== null) api.setDraftNotes(liveDraft.notes).catch(() => {});
      if (liveDraft.title !== null) api.setRecordingTitle(liveDraft.title).catch(() => {});
    });
    return () => {
      document.removeEventListener("visibilitychange", flush);
      sub.then((u) => u());
    };
  }, [recorder.started_at]);

  const column = useRef<HTMLDivElement>(null);
  useNotesFocus(column, active);

  const startedLabel = useMemo(
    () => (recorder.started_at ? new Date(recorder.started_at) : new Date()).toLocaleDateString(undefined, { weekday: "long", day: "numeric", month: "long" }),
    [recorder.started_at],
  );
  const rolling = useRolling(recorder);
  const notice = recorder.finishing ? `${FINISHING}…` : recorder.stopping ? null : rollingNotice(rolling);
  const kindLabel = recorder.kind === "call" ? "Call" : "In person";
  const oneColumn = useOneColumn();
  const [side, setSide] = useState<Side>("notes");
  const notesHidden = oneColumn && side !== "notes";

  const top = new Set(topLines({ alert: !!recorder.capture_alert, question: !!recorder.question, capture: !!recorder.capture_note, rolling: !!notice }, true).shown);

  return (
    <div className={`page page-live${oneColumn ? " page-compact" : ""}`}>
      {oneColumn && <SideSwitch side={side} onSide={setSide} transcriptLabel="Live transcript" />}
      {/* Hidden, not removed, so the caret and the scroll stay where you left them. */}
      <div ref={column} className={`notes-col${notesHidden ? " is-hidden" : ""}`}>
        <TitleArea placeholder="Untitled meeting" value={title} onChange={setTitle} />
        <div className="meta-line">
          <span>{startedLabel}</span>
          <span className="dot-sep" />
          <span>{kindLabel}</span>
          {sides && <SideLevels sides={sides} />}
        </div>
        {top.has("alert") && (
          <div className="callout callout-error" role="alert">
            <p>{recorder.capture_alert}</p>
            {recorder.capture_alert_mic && <button className="link-btn" onClick={onChangeMic}>Change microphone</button>}
          </div>
        )}
        {top.has("question") && recorder.question && (
          <MeetingQuestion
            meetings={recorder.question.meetings}
            live
            onPick={(c) => api.pickLiveMeeting(c.id).then((t) => setTitle((typed) => typed.trim() ? typed : t ?? "")).catch((e) => notify(errorText(e), "error"))}
            onDismiss={() => { api.dismissLiveQuestion().catch(() => {}); }}
          />
        )}
        {top.has("capture") && <p className="quiet-note rolling-note capture-note" role="status">{recorder.capture_note}</p>}
        {top.has("rolling") && <p className="quiet-note rolling-note" role="status">{notice}</p>}
        <NotesEditor
          value={notes}
          onChange={setNotes}
          autoFocus
          placeholder={"Type notes as you go.\nThe transcript is taken for you, so write only what matters."}
        />
      </div>
      {!oneColumn && <Rule level={tick.level} live dead={dead} />}
      {(!oneColumn || side === "transcript") && <LiveTranscript lines={lines} call={recorder.kind === "call"} />}
    </div>
  );
}

/** Keeps the caret in the notes during a recording (D73). Settings hides this view, and a
 * hidden field loses focus, so notes typed after Back went nowhere: focus returns when the
 * view does, unless a field has focus. A printable key pressed with nothing to type in goes
 * to the notes too, and the browser types it there. */
function useNotesFocus(column: React.RefObject<HTMLDivElement | null>, active: boolean) {
  const wasActive = useRef(active);
  useEffect(() => {
    const notes = () => column.current?.querySelector<HTMLTextAreaElement>("textarea.notes");
    if (active && !wasActive.current && !isEditable(document.activeElement)) notes()?.focus();
    wasActive.current = active;
    if (!active) return;
    const onKey = (e: KeyboardEvent) => {
      const bare = e.target === document.body || e.target === document.documentElement;
      if (!keyGoesToNotes({ key: e.key, defaultPrevented: e.defaultPrevented, composing: e.isComposing, meta: e.metaKey, ctrl: e.ctrlKey, alt: e.altKey, inEditable: isEditable(e.target), onBarePage: bare })) return;
      notes()?.focus();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [active, column]);
}

/** How far transcribing during the meeting has come. The `rolling` event is newer than
 * the recorder snapshot, so it wins. A new recording starts again from its own snapshot. */
function useRolling(recorder: RecorderView): RollingProgress | null {
  const [seen, setSeen] = useState<{ session: string | null; p: RollingProgress } | null>(null);
  useEffect(() => {
    const sub = on<RollingProgress>("rolling", (p) => setSeen({ session: recorder.started_at, p }));
    return () => { sub.then((u) => u()); };
  }, [recorder.started_at]);
  return seen && seen.session === recorder.started_at ? seen.p : recorder.rolling ?? null;
}

/** audio_level is a 0–100 RMS figure; a square root makes quiet speech visible. */
const height = (level: number) => Math.min(1, Math.sqrt(Math.max(0, level) / 60));

/** A meter for each side of a call, as the one rule cannot show that one side is dead. */
function SideLevels({ sides }: { sides: Sides }) {
  const side = (name: string, level: number, lost: boolean) => (
    <span className={`side-level${lost ? " is-lost" : ""}`}>
      {name}
      <span className="side-bar" aria-hidden><span style={{ width: `${Math.round((lost ? 0 : height(level)) * 100)}%` }} /></span>
      {lost && <span className="side-lost">not recorded</span>}
    </span>
  );
  return (
    <span className="side-levels">
      {side("You", sides.you, sides.you_lost)}
      {side("Them", sides.them, sides.them_lost)}
    </span>
  );
}

export function Rule({ level, live, dead }: { level: number; live: boolean; dead?: boolean }) {
  const v = live && !dead ? height(level) : 0;
  return (
    <div className={`rule ${live ? (dead ? "rule-dead" : "rule-live") : ""}`} aria-hidden style={{ ["--level" as string]: v.toFixed(3) }}>
      <div className="rule-meter" />
    </div>
  );
}

/** Memoised: the level meter updates twice a second, the lines only when one arrives.
 * With `draft`, the same lines after Stop, until the final transcript replaces them. */
export const LiveTranscript = memo(function LiveTranscript({ lines, call, draft }: { lines: LiveLine[]; call: boolean; draft?: boolean }) {
  const end = useRef<HTMLDivElement>(null);
  const box = useRef<HTMLDivElement>(null);
  const pinned = useRef(true);

  useEffect(() => {
    if (pinned.current) end.current?.scrollIntoView({ block: "end" });
  }, [lines.length]);

  const onScroll = () => {
    const el = box.current;
    if (el) pinned.current = el.scrollHeight - el.scrollTop - el.clientHeight < 40;
  };

  return (
    <aside className={`transcript-col ${draft ? "draft-transcript" : ""}`} ref={box} onScroll={onScroll} aria-label={draft ? "Draft transcript" : "Live transcript"} aria-live={draft ? undefined : "polite"}>
      <div className="col-label">
        {draft ? "Draft transcript" : "Live transcript"}
        {call && <span className="hint" title="Guessed from which side was louder. Real speaker names come after the meeting.">You / Them are approximate</span>}
      </div>
      {draft && <p className="draft-note">Draft from the live transcript. The final transcript replaces it.</p>}
      {lines.length === 0 ? (
        <p className="transcript-empty">Listening… Lines appear here a few seconds after they're spoken.</p>
      ) : (
        lines.map((l, i) => <LiveLineRow key={l.line} line={l} showSpeaker={call && !!l.speaker && l.speaker !== lines[i - 1]?.speaker} />)
      )}
      <div ref={end} />
    </aside>
  );
});

/** One live line. Memoised, so a new line doesn't re-render the hundreds before it. */
const LiveLineRow = memo(function LiveLineRow({ line, showSpeaker }: { line: LiveLine; showSpeaker: boolean }) {
  return (
    <div className={`live-line ${line.speaker ?? ""}`}>
      {showSpeaker && <div className="live-speaker">{line.speaker === "you" ? "You" : "Them"}</div>}
      <span className="ts mono">{clock(line.offset_ms / 1000)}</span>
      <span className="live-text">{line.text}</span>
    </div>
  );
});
