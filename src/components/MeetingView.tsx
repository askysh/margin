import { Fragment, memo, useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { flushSync } from "react-dom";
import { ask } from "@tauri-apps/plugin-dialog";
import { api, errorText, on, type Job, type JobFacts, type LoadedNotes, type MeetingDetail, type MeetingsChanged, type Question, type Speaker, type Turn } from "../api";
import { bySpeaker, copyText, hasJoined, isRawSpeaker, saySlow, speakerNames, useDebounced, withNames } from "../util";
import { factRows } from "../facts";
import { durationSecs, durationText, readyNote, whenParts } from "../times";
import { Markdown } from "./Markdown";
import { MeetingQuestion } from "./MeetingQuestion";
import { NotesEditor } from "./NotesEditor";
import { Rule } from "./LiveView";
import { ActionItems } from "./ActionItems";
import { AudioPlayer, type AudioHandle } from "./AudioPlayer";
import { MoreMenu } from "./MoreMenu";
import { CopyMenu } from "./CopyMenu";
import { ConflictPanel } from "./ConflictPanel";
import { RemovedLines } from "./RemovedLines";
import { PeopleLine } from "./PeopleLine";
import { TitleField } from "./TitleField";
import { SideSwitch, useOneColumn, type Side } from "./Compact";
import { FolderChip } from "./Folders";
import { topLines, type TopLine } from "../topLines";
import { loadedNotes, sameNotes, storedNotes } from "../notes";
import { renameChoices } from "../people";
import { missingLine, missingRows } from "../missing";
import { speakerTones } from "../speakerColors";
import { AddWord, SelectionButton } from "./AddWord";
import { showLine, type Find } from "../find";
import { ACTION_HEADING, meetingMarkdown, summaryMarkdown, transcriptMarkdown, tsSeconds, withoutCoverage } from "../meetingMarkdown";
import { APP_NAME, DEVICE, isWindows, SHOW_IN_FILES } from "../platform";
import { isNote, noteParagraphs, type FirstCopy } from "../added";
import { NoteText } from "./NoteText";
import { useSlow } from "../useSlow";

interface Props {
  path: string;
  notify: (t: string, tone?: "info" | "error") => void;
  onChanged: () => void;
  onDeleted: () => void;
  /** Open the meeting that was made from this Note, or the Note that this meeting came from. */
  onOpenCopy: (copy: FirstCopy) => void;
  /** The job that is still finishing this file (separating speakers, saving), or null.
   * Notes typed meanwhile go into the job's draft; edits that rewrite the file wait. */
  job: Job | null;
  /** Show the meetings this person was in. */
  onPerson?: (name: string) => void;
  /** Open another meeting: the one that stays after a conflict copy is resolved (D212). */
  onOpen?: (path: string) => void;
  /** Your name from Settings, to show you as "You" in the people line. */
  userName: string;
  /** The line of a search result: show it (D121). */
  find?: Find;
  /** "Names and words to spell right" changed here (D128). */
  onWords?: (words: string[]) => void;
}

type SaveState = "idle" | "saving" | "saved" | "error";

// Memoised so a recording's clock, ticking in App, doesn't re-render a long transcript.
export const MeetingView = memo(function MeetingView({ path, notify, onChanged, onDeleted, onOpenCopy, job, onPerson, userName, find, onWords, onOpen }: Props) {
  const processing = !!job;
  const [read, setM] = useState<MeetingDetail | null>(null);
  // The file can have more than one label for a person. Show one, or each label (D106).
  const [everyLabel, setEveryLabel] = useState(false);
  const m = useMemo(() => read && bySpeaker(read, everyLabel), [read, everyLabel]);
  const [error, setError] = useState<string | null>(null);
  const slow = useSlow(!read && !error);
  const [notes, setNotes] = useState("");
  const [save, setSave] = useState<SaveState>("idle");
  const [showTranscript, setShowTranscript] = useState(true);
  // A narrow window shows one column. The audio player lives in the notes column, so that
  // column is hidden, not removed, while the transcript shows: a timestamp still plays.
  const oneColumn = useOneColumn();
  const [side, setSide] = useState<Side>("notes");
  const [summarizing, setSummarizing] = useState(false);
  // Margin writes the summary after processing (D40); this follows that run.
  const [writing, setWriting] = useState(false);
  const [details, setDetails] = useState(false);
  const [everyLine, setEveryLine] = useState(false);
  const player = useRef<AudioHandle>(null);
  // The box for a word of the transcript (D128). The last selection, for the menu.
  const [adding, setAdding] = useState<{ word: string | null } | null>(null);
  const lastWord = useRef<string | null>(null);
  const [activeTurn, setActiveTurn] = useState(-1);
  // Every edit bumps `edits`; a save records the count it wrote. Unsaved = they differ.
  // Saves run one at a time, so an older save can never land after a newer one.
  const edits = useRef(0);
  const saved = useRef(0);
  const queue = useRef<Promise<void>>(Promise.resolve());
  const unsaved = () => edits.current !== saved.current;

  // Focus and save refreshes usually read back the same file: keep the rendered one then.
  const lastRead = useRef("");
  const loaded = useRef<LoadedNotes>({ notes: "", revision: "" });
  const notesNow = useRef(notes);
  notesNow.current = notes;
  const load = useCallback(() => {
    api
      .readMeeting(path)
      .then((d) => {
        const json = JSON.stringify(d);
        if (json === lastRead.current) return;
        lastRead.current = json;
        setM(d);
        loaded.current = loadedNotes(loaded.current, d, unsaved());
        // The file has the trimmed copy of a save. Taking it would move the caret.
        if (edits.current === saved.current && !sameNotes(notesNow.current, d.notes)) setNotes(d.notes);
        if (d.typed_on && !diskChangedRef.current) {
          // The page was reloaded before an answer. The draft is still not saved.
          if (!unsaved()) edits.current++;
          askAboutDisk();
        }
      })
      .catch((e) => setError(errorText(e)));
  }, [path]);

  // Each job stage can rewrite the file, and the last one fills in the speakers: read it
  // again in place. Unsaved notes and the scroll position stay as they are.
  const jobState = job?.state;
  useEffect(load, [load, jobState]);
  useEffect(() => { if (m) setWriting(m.summarizing); }, [m]);
  // "Is this Weekly review?", after a start by hand (D118).
  const [question, setQuestion] = useState<Question | null>(null);
  useEffect(() => {
    let live = true;
    const read = () => { api.meetingQuestion(path).then((q) => live && setQuestion(q)).catch(() => {}); };
    setQuestion(null);
    read();
    const subs = [on<null>("meeting-questions", read), on<unknown>("calendars", read), on<unknown>("folders", read)];
    return () => { live = false; subs.forEach((s) => s.then((u) => u())); };
  }, [path]);
  // The facts of the job that wrote this file, for Details. An older meeting has none.
  const [facts, setFacts] = useState<JobFacts | null>(null);
  useEffect(() => {
    let live = true;
    setFacts(null);
    api.meetingFacts(path).then((f) => live && setFacts(f)).catch(() => {});
    return () => { live = false; };
  }, [path, jobState]);
  useEffect(() => {
    const sub = on<{ path: string; running: boolean; error?: string | null }>("summary-status", (e) => {
      if (e.path !== path) return;
      setWriting(e.running);
      if (!e.running) {
        load();
        onChanged();
        if (e.error) notify(`No summary: ${e.error}`, "error");
      }
    });
    return () => { sub.then((u) => u()); };
  }, [path, load, onChanged, notify]);
  useEffect(() => {
    // Pick up edits made in Obsidian or another editor, unless there are unsaved changes here.
    const f = () => !unsaved() && load();
    window.addEventListener("focus", f);
    return () => window.removeEventListener("focus", f);
  }, [load]);
  // Another app changed this file while it is open (D211). Unsaved notes are never
  // overwritten: the view asks first. A job or a summary rewrites the file itself and
  // reloads the view, so those changes are left to them.
  // While the question shows, autosave writes only a draft, so the answer decides what the
  // file gets, and a crash or a Quit loses nothing.
  const [diskChanged, setDiskChanged] = useState(false);
  const diskChangedRef = useRef(false);
  diskChangedRef.current = diskChanged;
  const busyRef = useRef(false);
  busyRef.current = processing || writing || summarizing;
  const askAboutDisk = () => {
    diskChangedRef.current = true;
    setDiskChanged(true);
  };
  useEffect(() => {
    const sub = on<MeetingsChanged>("meetings-changed", ({ changed }) => {
      if (!changed.includes(path) || busyRef.current) return;
      if (!unsaved()) return load();
      askAboutDisk();
      saveNotes(notesNow.current);
    });
    return () => { sub.then((u) => u()); };
  }, [path, load]);
  const reloadFromDisk = () => {
    setDiskChanged(false);
    // Waits for a save already under way, then drops the edits that are not saved.
    queue.current = queue.current.then(async () => {
      try {
        await api.dropTypedNotes(path);
      } catch (e) {
        askAboutDisk();
        return notify(errorText(e), "error");
      }
      saved.current = edits.current;
      setSave("idle");
      lastRead.current = "";
      load();
    });
  };
  const keepMine = () => {
    diskChangedRef.current = false;
    setDiskChanged(false);
    saveNotes(notesNow.current, "replace");
  };
  useDebounced(notes, 600, (v) => saveNotes(v));
  // After the view is gone, nobody can answer the question. So the file gets both texts.
  const leave = useRef(() => {});
  leave.current = () => saveNotes(notesNow.current, "merge");
  useEffect(() => () => leave.current(), []);
  function saveNotes(v: string, how: "save" | "merge" | "replace" = "save") {
    if (!unsaved()) return;
    const upTo = edits.current;
    setSave("saving");
    queue.current = queue.current.then(async () => {
      // An earlier save in the queue wrote these edits, or Reload dropped them.
      if (saved.current >= upTo) return;
      const hold = how === "save" && diskChangedRef.current;
      try {
        const result = await api.saveNotes(path, v, hold ? "hold" : how, loaded.current);
        if (result === "ask") askAboutDisk();
        if (hold || result === "ask") return setSave("idle");
        // The file has these notes and the change of the other app, so nothing is left to ask.
        const outside = result === "reload" || diskChangedRef.current;
        diskChangedRef.current = false;
        setDiskChanged(false);
        saved.current = Math.max(saved.current, upTo);
        loaded.current = { ...loaded.current, notes: storedNotes(v) };
        if (!unsaved()) setSave("saved");
        if (outside) load();
        onChanged();
      } catch (e) {
        setSave("error");
        notify(`Notes not saved: ${errorText(e)}`, "error");
      }
    });
  }

  // One display name per label, used by chips and transcript rows alike.
  const names = useMemo(() => speakerNames(m?.speakers ?? []), [m]);

  // The colour of each speaker, from the joined view, so the file labels keep it (D112).
  const tones = useMemo(() => (read ? speakerTones(read) : new Map<string, string>()), [read]);
  // When this meeting was opened. The ready time does not move while you read or type.
  const openedAt = useMemo(() => Date.now(), [path, read?.times?.ready_at]);

  // Transcript start times in seconds, for following playback.
  const starts = useMemo(() => (m?.transcript ?? []).map((t) => tsSeconds(t.ts)), [m]);
  const onTime = useCallback(
    (secs: number) => {
      let i = -1;
      while (i + 1 < starts.length && starts[i + 1] <= secs) i++;
      setActiveTurn(i);
    },
    [starts],
  );

  // A search result opens the meeting at its line. The column that has it must show first,
  // so the page scrolls two frames later.
  const page = useRef<HTMLDivElement>(null);
  const shownFind = useRef(0);
  useEffect(() => {
    if (!find || !m || shownFind.current === find.n) return;
    shownFind.current = find.n;
    if (find.section === "Transcript") {
      setSide("transcript");
      setShowTranscript(true);
    } else setSide("notes");
    requestAnimationFrame(() => requestAnimationFrame(() => page.current && showLine(page.current, find, (t) => withNames(t, names))));
  }, [find, m, names]);

  // The empty paper below the notes is part of the notepad: a click there puts the caret
  // at the end of the notes (D112).
  const toEndOfNotes = (e: React.MouseEvent<HTMLDivElement>) => {
    const box = e.currentTarget.querySelector<HTMLTextAreaElement>("textarea.notes");
    // A drag that selects text also ends in a click.
    if (!box || e.target !== e.currentTarget || e.clientY <= box.getBoundingClientRect().bottom || window.getSelection()?.toString()) return;
    box.focus();
    box.setSelectionRange(box.value.length, box.value.length);
  };

  if (error) return <div className="page page-empty"><p className="empty-title">Couldn't open this meeting</p><p className="empty-body">{error}</p></div>;
  if (!m) return slow ? <div className="page page-empty" role="status"><p className="empty-title">Opening the meeting…</p><p className="empty-body">If the file is only in the cloud, it downloads first.</p></div> : <div className="page" />;

  // A Note shows its words in place of a transcript column (D108).
  const note = isNote(m);
  const hasActions = m.action_items.length > 0;
  // The action items block replaces core's plain checklist section.
  const sections = m.sections.map((s) => ({ ...s, ...withoutCoverage(withNames(s.body, names)) }));
  const summaryIncomplete = sections.some((s) => s.incomplete);
  const summary = sections.filter((s) => s.body.trim() && !(hasActions && s.heading === ACTION_HEADING));
  const hasSummary = summary.some((s) => s.heading === "Summary");
  const copyChoices = [
    hasSummary && { label: "Summary", hint: "The summary sections", done: "Summary copied.", text: () => summaryMarkdown(m, names) },
    notes.trim() && { label: "Your notes", hint: "What you typed", done: "Notes copied.", text: () => notes.trim() + "\n" },
    note && { label: "Text", hint: "The words of this note", done: "Text copied.", text: () => noteParagraphs(m.transcript, tsSeconds).join("\n\n") + "\n" },
    !note && m.transcript.length > 0 && { label: "Transcript", hint: "Every line, with speakers and times", done: "Transcript copied.", text: () => transcriptMarkdown(m, names) + "\n" },
    { label: note ? "Whole note" : "Whole meeting", hint: note ? "Title, summary, your notes and text" : "Title, summary, notes and transcript", done: note ? "Note copied." : "Meeting copied.", text: () => meetingMarkdown(m, names, notes) },
  ].filter((c) => !!c) as Parameters<typeof CopyMenu>[0]["choices"];

  const summarize = async () => {
    if (hasSummary) {
      const sure = await ask("The current summary and action items are replaced. Your notes and the transcript stay as they are.", {
        title: "Summarize this meeting again?",
        kind: "info",
        okLabel: "Summarize again",
        cancelLabel: "Cancel",
      });
      if (!sure) return;
    }
    setSummarizing(true);
    try {
      await api.summarize(path);
      load();
      onChanged();
      notify(hasSummary ? "Summary updated." : "Summary added.");
    } catch (e) {
      notify(errorText(e), "error");
    } finally {
      // This run is over, so no summary is being written. A failed run leaves the file as
      // it was, so `load` reads nothing new and can't clear it.
      setSummarizing(false);
      setWriting(false);
    }
  };

  // Shown once the job is done. Until then the "Finishing" line says what is happening.
  const ready = job ? { line: null, detail: null } : readyNote(m.times, openedAt);
  const rows = [...(ready.detail ? [{ label: "Ready", lines: [ready.detail] }] : []), ...factRows(facts, DEVICE)];
  const copyDiagnostics = async () => {
    if (!facts) return;
    try {
      const text = await api.diagnosticsText(facts.job_id);
      notify(text && (await copyText(text)) ? "Diagnostics copied." : "Couldn't copy to the clipboard.", "info");
    } catch (e) {
      notify(errorText(e), "error");
    }
  };

  const trash = async () => {
    const sure = await ask(`“${m.title}” and its audio will be moved to the Trash. You can restore them from there.`, {
      title: "Move this meeting to the Trash?",
      kind: "warning",
      okLabel: "Move to Trash",
      cancelLabel: "Cancel",
    });
    if (!sure) return;
    try {
      await saySlow(api.trashMeeting(path), () => notify("Moving to the Trash…"));
      notify("Moved to the Trash.");
      onDeleted();
    } catch (e) {
      notify(errorText(e), "error");
    }
  };

  const toMeeting = async () => {
    if (m.made_into) return onOpenCopy(m.made_into);
    const sure = await ask(`${APP_NAME} transcribes a copy of the recording and tells the speakers apart. The meeting is a new file. This note stays as it is, with your text and its audio.`, {
      title: "Make a meeting from this note?",
      kind: "info",
      okLabel: "Turn into a meeting",
      cancelLabel: "Cancel",
    });
    if (!sure) return;
    api.noteToMeeting(path).then(onOpenCopy).catch((e) => notify(errorText(e), "error"));
  };

  const trashNote = async (from: FirstCopy) => {
    const sure = await ask(`The note “${from.title ?? "Note"}” and its audio will be moved to the Trash. You can restore them from there. This meeting stays, with its own audio.`, {
      title: "Move the note to the Trash?",
      kind: "warning",
      okLabel: "Move to Trash",
      cancelLabel: "Cancel",
    });
    if (!sure) return;
    try {
      await saySlow(api.trashMeeting(from.path!), () => notify("Moving to the Trash…"));
      notify("Note moved to the Trash.");
      load();
      onChanged();
    } catch (e) {
      notify(errorText(e), "error");
    }
  };

  const hasTranscript = !note && m.transcript.length > 0;
  const when = [note ? "Note" : "", ...whenParts(m.date, m.times), durationText(m.duration)].filter(Boolean);
  const split = oneColumn && hasTranscript;
  const transcriptShown = hasTranscript && (oneColumn ? side === "transcript" : showTranscript);

  // The lines above the meeting: two at most, and the rest with one click (topLines.ts).
  const lost = missingLine(m.missing);
  const top = topLines({ finishing: !!job, "no-speech": m.status === "no-speech", question: !!question && !processing, audio: !!lost || !!m.capture_notice, origin: !!m.made_from || !!m.made_into }, false, everyLine);
  const lines: Partial<Record<TopLine, ReactNode>> = {
    finishing: job && (
      <p className="quiet-note finishing" role="status">
        <span className="spinner" aria-hidden />
        <span><strong>{finishingLabel(job.state)}</strong> You can read and add notes now. Renaming unlocks when it's done.</span>
      </p>
    ),
    "no-speech": (
      <div className="callout">
        <p><strong>No speech was detected in this recording.</strong> {m.added_from ? `${APP_NAME} found no words in “${m.added_from}”.` : <>Check that the right microphone is selected in
          {isWindows ? " Windows Settings → System → Sound, and for calls, that the PC was not muted." : ` System Settings → Sound, and for calls, that ${APP_NAME} is allowed to record system audio.`}</>}</p>
      </div>
    ),
    question: question && (
      <MeetingQuestion
        meetings={question.meetings}
        live={false}
        onPick={(c) => api.answerQuestion(path, c.id, c.folder?.id ?? null).catch((e) => notify(errorText(e), "error")).then(() => { load(); onChanged(); })}
        onDismiss={() => { api.dismissQuestion(path).catch(() => {}); }}
      />
    ),
    // What is missing and what the transcript holds are one subject, so they are one text.
    audio: m.capture_notice ? (
      <div className="callout">
        <p>{lost && <><span className="missing-line">{lost}</span> </>}{m.capture_notice}</p>
      </div>
    ) : <p className="quiet-note missing-line">{lost}</p>,
    origin: (
      <>
        {m.made_from && (
          <p className="quiet-note made-from">
            Made from your note <button className="link-btn" onClick={() => onOpenCopy(m.made_from!)}>{m.made_from.title ?? "Note"}</button>.{" "}
            <button className="link-btn" onClick={() => trashNote(m.made_from!)}>Move the note to the Trash</button>
          </p>
        )}
        {m.made_into && (
          <p className="quiet-note made-from">
            {m.made_into.path ? `${APP_NAME} made a meeting from this note: ` : "The meeting from this note is not ready: "}
            <button className="link-btn" onClick={() => onOpenCopy(m.made_into!)}>{m.made_into.title ?? "Open it"}</button>
          </p>
        )}
      </>
    ),
  };

  return (
    <div ref={page} className={`page page-meeting ${split || transcriptShown ? "" : "no-transcript"}${split ? " page-compact" : ""}`}>
      {split && <SideSwitch side={side} onSide={setSide} />}
      <div className={`notes-col${split && side !== "notes" ? " is-hidden" : ""}`} onClick={toEndOfNotes}>
        <TitleField
          value={m.title}
          disabled={processing}
          onSave={async (t) => {
            try {
              await api.setMeetingTitle(path, t);
              load();
              onChanged();
            } catch (e) {
              notify(errorText(e), "error");
            }
          }}
        />
        <div className="meta">
          <div className="meta-line meta-parts">
            {/* Day · start – Stop · duration · ready · folder · Details. Each part brings its own dot, and
                a dot that starts a line is clipped, so a wrap leaves no dot at a line end (D58). */}
            {when.map((part, i) => <span key={i}>{part}</span>)}
            {ready.line && <span className="meta-ready">{ready.line}</span>}
            <FolderChip path={path} folder={m.folder} />
            {rows.length > 0 && (
              <span>
                <button className="link-btn details-btn" aria-expanded={details} onClick={() => setDetails((d) => !d)}>
                  {details ? "Hide details" : "Details"}
                </button>
              </span>
            )}
          </div>
          <PeopleLine attendees={m.attendees} userName={userName} onPerson={onPerson} />
          {details && rows.length > 0 && (
            <dl className="facts">
              {rows.map((r) => (
                <div key={r.label} className="facts-row">
                  <dt>{r.label}</dt>
                  <dd>{r.lines.map((l, i) => <span key={i}>{l}</span>)}</dd>
                </div>
              ))}
            </dl>
          )}
        </div>
        <div className="actions">
          <CopyMenu choices={copyChoices} notify={notify} />
          {m.transcript.length > 0 && (
            // The one filled button: a meeting with no summary yet asks for one first.
            <button className={`btn btn-sm ${hasSummary ? "btn-quiet" : "btn-primary"}`} onClick={summarize} disabled={summarizing || writing || processing}>
              {summarizing || writing ? "Summarizing…" : hasSummary ? "Summarize again" : "Summarize"}
            </button>
          )}
          {hasTranscript && !oneColumn && (
            <button className="btn btn-quiet btn-sm" onClick={() => setShowTranscript((s) => !s)}>{showTranscript ? "Hide transcript" : "Show transcript"}</button>
          )}
          <MoreMenu
            choices={[
              { label: SHOW_IN_FILES, onSelect: () => api.reveal(path) },
              ...(note && m.has_audio && !processing ? [{ label: "Turn into a meeting…", onSelect: toMeeting }] : []),
              ...(hasTranscript ? [{ label: "Add to names and words…", onSelect: () => setAdding({ word: lastWord.current }) }] : []),
              ...(facts ? [{ label: "Copy diagnostics", onSelect: copyDiagnostics }] : []),
              ...(m.in_obsidian_vault ? [{ label: "Open in Obsidian", onSelect: () => api.openInObsidian(path).catch((e) => notify(errorText(e), "error")) }] : []),
              { label: "Move to Trash…", onSelect: trash, danger: true },
            ]}
          />
        </div>

        {top.shown.map((line) => <Fragment key={line}>{lines[line]}</Fragment>)}
        {top.more > 0 && (
          <button className="link-btn more-lines" onClick={() => setEveryLine(true)}>{top.more === 1 ? "1 more note about this meeting" : `${top.more} more notes about this meeting`}</button>
        )}

        {diskChanged && (
          <div className="callout" role="alert">
            <p>
              <strong>Changed on disk. Reload?</strong> Another app changed this meeting while you typed. Reload drops your unsaved notes. Keep mine saves your notes over the notes in the file.{" "}
              <button className="link-btn" onClick={reloadFromDisk}>Reload</button>{" "}
              <button className="link-btn" onClick={keepMine}>Keep mine</button>
            </p>
          </div>
        )}

        {m.conflict_of && !processing && <ConflictPanel path={path} notify={notify} onKept={(kept) => (onOpen ? onOpen(kept) : onDeleted())} />}

        {m.has_audio && <AudioPlayer ref={player} path={path} knownSecs={durationSecs(m.duration)} onTime={onTime} />}

        {writing && !summarizing && (
          <p className="quiet-note writing-summary"><span className="spinner" aria-hidden /> Writing the summary. You can read and add notes meanwhile.</p>
        )}

        {note && <NoteText note={m} sections={summary} />}
        {!note && summary.map((s, i) => (
          <div key={s.heading}>
            <section className="summary-block" data-section={s.heading}>
              <h2 className="eyebrow">{s.heading}</h2>
              <Markdown source={s.body} />
            </section>
            {/* Action items follow the summary, where core puts its checklist. */}
            {hasActions && i === 0 && (
              <ActionItems path={path} items={m.action_items} names={names} locked={processing || writing || summarizing} notify={notify} onChanged={() => { load(); onChanged(); }} />
            )}
          </div>
        ))}
        {summaryIncomplete && (
          <p className="quiet-note">Part of the meeting did not reach the summarizer, so this summary can miss things. Summarize again to try once more.</p>
        )}
        {hasActions && (note || summary.length === 0) && (
          <ActionItems path={path} items={m.action_items} names={names} locked={processing || writing || summarizing} notify={notify} onChanged={() => { load(); onChanged(); }} />
        )}

        {m.screens && (
          <section className="summary-block" data-section="Screens">
            <h2 className="eyebrow">Screens</h2>
            <p className="quiet-note">
              The pictures and this text stay on this {DEVICE}. They are not in the meeting file, so Ask and Copy do not have them.{" "}
              <button className="link-btn" onClick={() => api.reveal(m.screens!.folder)}>{SHOW_IN_FILES}</button>
            </p>
            <Markdown source={m.screens.text} />
          </section>
        )}

        <RemovedLines path={path} version={m} locked={processing || writing || summarizing} notify={notify} onBack={() => { load(); onChanged(); }} />

        <section className="your-notes">
          <h2 className="eyebrow">
            Your notes
            <span className={`save-state ${save}`}>{save === "saving" ? "Saving…" : save === "saved" ? "Saved" : save === "error" ? "Not saved" : ""}</span>
          </h2>
          <NotesEditor
            minLines={3}
            value={notes}
            onChange={(v) => { edits.current++; setSave("idle"); setNotes(v); }}
            placeholder="Add notes. They're saved into the meeting file."
          />
        </section>
      </div>
      {transcriptShown && (
        <>
          {!oneColumn && <Rule level={0} live={false} />}
          <Transcript
            meeting={m}
            names={names}
            tones={tones}
            userName={userName}
            locked={processing}
            everyLabel={everyLabel}
            onEveryLabel={read && (everyLabel || hasJoined(read)) ? setEveryLabel : undefined}
            onRenamed={() => { load(); onChanged(); }}
            notify={notify}
            active={activeTurn}
            onSeek={m.has_audio ? (secs) => player.current?.playFrom(secs) : undefined}
            lastWord={lastWord}
            onAddWord={(word) => setAdding({ word })}
          />
        </>
      )}
      {adding && <AddWord word={adding.word} onClose={() => setAdding(null)} onSaved={(words) => onWords?.(words)} notify={notify} />}
    </div>
  );
});

function finishingLabel(state: Job["state"]) {
  if (state === "summarizing") return "Finishing: summarizing…";
  if (state === "saving") return "Finishing: saving…";
  return "Finishing: separating speakers…";
}

function Transcript({ meeting, names, tones, userName, locked, everyLabel, onEveryLabel, onRenamed, notify, active, onSeek, lastWord, onAddWord }: {
  meeting: MeetingDetail;
  names: Map<string, string>;
  /** The colour class of each label. */
  tones: Map<string, string>;
  userName: string;
  locked: boolean;
  /** Each label of the file stands alone, to check or undo a join. */
  everyLabel: boolean;
  /** Not given when the file has one label for each person: there is nothing to check. */
  onEveryLabel?: (on: boolean) => void;
  onRenamed: () => void;
  notify: Props["notify"];
  /** The turn the recording is playing, or -1. */
  active: number;
  onSeek?: (secs: number) => void;
  /** The last word that was selected here. */
  lastWord: { current: string | null };
  onAddWord: (word: string) => void;
}) {
  const [renaming, setRenaming] = useState<string | null>(null);
  const column = useRef<HTMLElement>(null);
  const turns = meeting.transcript;
  const missing = useMemo(() => missingRows(meeting.missing, turns), [meeting.missing, turns]);
  const gapsAt = (i: number) => missing.get(i)?.map((line) => <p key={line} className="turn-missing">{line}</p>);
  const hasSpeakers = meeting.speakers.length > 0;
  // Lines that no person can have for certain are not one more person, so their chip comes last.
  const chips = [...meeting.speakers].sort((a, b) => Number(a.unsure) - Number(b.unsure));

  return (
    <aside className="transcript-col" aria-label="Transcript" ref={column}>
      <SelectionButton column={column} last={lastWord} onAdd={onAddWord} />
      <div className="col-label">Transcript</div>
      {hasSpeakers && !locked && (
        <div className="speakers">
          {chips.map((s) => (
            <SpeakerChip
              key={s.label}
              speaker={s}
              tone={tones.get(s.label) ?? ""}
              choices={renaming === s.label ? renameChoices(meeting.attendees, userName, meeting.speakers, s) : []}
              blank={isRawSpeaker(s.label) && !s.name}
              open={renaming === s.label}
              onOpen={() => setRenaming(renaming === s.label ? null : s.label)}
              onClose={() => setRenaming(null)}
              path={meeting.path}
              onRenamed={(msg) => { setRenaming(null); onRenamed(); notify(msg); }}
              notify={notify}
            />
          ))}
          {onEveryLabel && (
            <button className="link-btn" title={`${APP_NAME} shows two or more labels of the file as one person. Check them, or name one alone.`} onClick={() => { setRenaming(null); onEveryLabel(!everyLabel); }}>
              {everyLabel ? "Show people" : "Show file labels"}
            </button>
          )}
        </div>
      )}
      {turns.map((t, i) => (
        <Fragment key={i}>
        {gapsAt(i)}
        <TurnRow
          turn={t}
          showSpeaker={!!t.speaker && t.speaker !== turns[i - 1]?.speaker}
          display={t.speaker ? names.get(t.speaker) ?? t.speaker : ""}
          tone={(t.speaker && tones.get(t.speaker)) || ""}
          onSpeaker={() => !locked && t.speaker && setRenaming(t.speaker)}
          active={i === active}
          onSeek={onSeek}
        />
        </Fragment>
      ))}
      {gapsAt(turns.length)}
    </aside>
  );
}

function TurnRow({ turn, showSpeaker, display, tone, onSpeaker, active, onSeek }: {
  turn: Turn;
  showSpeaker: boolean;
  display: string;
  tone: string;
  onSpeaker: () => void;
  active: boolean;
  onSeek?: (secs: number) => void;
}) {
  const row = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (active) row.current?.scrollIntoView({ block: "nearest", behavior: "smooth" });
  }, [active]);
  return (
    <div className={`turn ${active ? "playing" : ""}`} ref={row}>
      {showSpeaker && (
        <button className={`turn-speaker ${tone}`} onClick={onSpeaker} title="Rename this speaker">
          {display}
        </button>
      )}
      {onSeek ? (
        <button className="ts ts-btn mono" onClick={() => onSeek(tsSeconds(turn.ts))} title="Play from here">{turn.ts}</button>
      ) : (
        <span className="ts mono">{turn.ts}</span>
      )}
      <span className="turn-text">{turn.text}</span>
    </div>
  );
}

function SpeakerChip(props: {
  speaker: Speaker;
  tone: string;
  /** People of the meeting who no speaker has yet. */
  choices: string[];
  /** The file has no name for these lines, so the name box starts empty. */
  blank: boolean;
  open: boolean;
  onOpen: () => void;
  onClose: () => void;
  path: string;
  onRenamed: (msg: string) => void;
  notify: Props["notify"];
}) {
  const { label, labels, display, unsure } = props.speaker;
  const [name, setName] = useState(props.blank ? "" : display);
  const [remember, setRemember] = useState(true);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (props.open) setName(props.blank ? "" : display);
  }, [props.open, props.blank, display]);

  // A click on a person only fills the box. A wrong click must not rename anyone, or save a
  // voice under the wrong name, so "Rename everywhere" or Return confirms (D112).
  const confirm = useRef<HTMLButtonElement>(null);
  const pick = (choice: string) => {
    flushSync(() => setName(choice));
    confirm.current?.focus();
  };
  // You need no name. Another speaker with none says so under the pointer.
  const unnamed = props.blank && !props.speaker.you;
  const inFile = labels.length > 1 ? `In the file: ${labels.join(", ")}` : "";
  const hint = [unnamed ? (unsure ? "Name these lines" : "Name this speaker") : "", inFile].filter(Boolean).join("\n");

  const rename = async (to: string) => {
    if (!to) return;
    setBusy(true);
    try {
      const r = await api.renameSpeaker(props.path, labels, to, remember);
      props.onRenamed(r.note ?? (r.voice_saved ? `Renamed to ${to}. ${APP_NAME} will recognize this voice next time.` : `Renamed to ${to}.`));
    } catch (err) {
      props.notify(errorText(err), "error");
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="chip-wrap">
      <button className={`chip ${props.tone}${unnamed ? " unnamed" : ""}${unsure ? " unsure" : ""}`} title={hint || undefined} onClick={props.onOpen} aria-expanded={props.open}>
        {display}
      </button>
      {props.open && (
        <form className="popover" onSubmit={(e) => { e.preventDefault(); void rename(name.trim()); }} onKeyDown={(e) => e.key === "Escape" && props.onClose()}>
          <label className="field-label" htmlFor={`rn-${label}`}>
            {unsure ? `Who said the lines that ${APP_NAME} could not match?` : display === "Them" ? "Who was on the other end of the call?" : display === "You" ? "Who was speaking on your mic?" : `Who is ${display}?`}
          </label>
          {props.choices.length > 0 && (
            <div className="name-choices" role="group" aria-label="People in this meeting">
              {props.choices.map((c) => (
                <button key={c} type="button" className="name-choice" disabled={busy} onClick={() => pick(c)}>{c}</button>
              ))}
            </div>
          )}
          <input id={`rn-${label}`} autoFocus value={name} onChange={(e) => setName(e.target.value)} placeholder="Type the person's name" />
          <label className="check">
            <input type="checkbox" checked={remember} onChange={(e) => setRemember(e.target.checked)} />
            Recognize this voice in future meetings
          </label>
          <div className="popover-actions">
            <button type="button" className="btn btn-quiet" onClick={props.onClose}>Cancel</button>
            <button ref={confirm} type="submit" className="btn btn-primary" disabled={busy || !name.trim()} title={name.trim() ? undefined : "Type the person's name first"}>Rename everywhere</button>
          </div>
        </form>
      )}
    </div>
  );
}
