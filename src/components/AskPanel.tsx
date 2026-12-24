import { Fragment, useCallback, useEffect, useRef, useState } from "react";
import { api, errorText, on, type ChatMessage, type ChatReadiness, type ChatThread } from "../api";
import { clock, fileName } from "../util";
import { Markdown, type LinkHandler } from "./Markdown";
import { keys } from "../platform";
import { askFolder } from "../folders";
import { useFolders } from "./Folders";

export type AskScope = "meeting" | "all";

interface Props {
  /** The meeting open in the window, if any. */
  meeting: { path: string; title: string; folder: string } | null;
  scope: AskScope;
  onScope: (s: AskScope) => void;
  onOpenMeeting: (path: string) => void;
  /** Open: the sheet. Closed: the bar at the bottom, or nothing when `bar` is false. */
  open: boolean;
  onOpen: () => void;
  onClose: () => void;
  /** Show the closed bar. Off while you record, so nothing sits on top of your notes. */
  bar: boolean;
}

const SIGN_IN_PLACEHOLDER = "Sign in to Claude to ask";

const SUGGESTIONS: Record<AskScope, string[]> = {
  meeting: ["What did I commit to?", "Draft a follow-up email", "What decisions were made?", "What questions are still open?"],
  all: ["What did I commit to this week?", "What decisions did we make recently?", "What's still open across my meetings?"],
};

/** Ask: a chat with Claude about the open meeting or about all meetings (D50). Closed, it
 * is a bar at the bottom of the window. A click or ⌘J opens it upward into a sheet, with
 * the question field where the bar was. It stays mounted while closed, so an answer keeps
 * streaming and a half-typed question waits for you. */
export function AskPanel({ meeting, scope, onScope, onOpenMeeting, open, onOpen, onClose, bar }: Props) {
  const about = scope === "meeting" && meeting ? meeting : null;
  const path = about?.path ?? null;
  // With folders, Ask is about one folder, because each has its own Claude account (D107).
  const { started, folders, place } = useFolders();
  const [picked, setPicked] = useState<string | null>(null);
  const answering = folders.filter((f) => f.claude);
  const folder = about || !started ? null : answering.find((f) => f.id === picked) ?? folders.find((f) => f.id === askFolder(folders, place, meeting?.folder ?? null)) ?? null;
  const folderId = folder?.id ?? null;
  // The folder of the sidebar wins again when it changes.
  useEffect(() => setPicked(null), [place]);
  const target = `${path ?? ""}|${folderId ?? ""}`;
  const [thread, setThread] = useState<ChatThread | null>(null);
  const [ready, setReady] = useState<ChatReadiness | null>(null);
  const [partial, setPartial] = useState("");
  const [activity, setActivity] = useState<string | null>(null);
  const [startedAt, setStartedAt] = useState(0);
  const [sendError, setSendError] = useState<string | null>(null);
  const [draft, setDraft] = useState("");
  const keyRef = useRef<string | null>(null);
  // Counts finished turns, so a send that resolves after its own "chat-done" is ignored.
  const doneSeq = useRef(0);
  // Counts stream events, so a late send reply doesn't wipe text that already arrived.
  const streamSeq = useRef(0);
  const input = useRef<HTMLTextAreaElement>(null);
  const body = useRef<HTMLDivElement>(null);
  const sheet = useRef<HTMLElement>(null);
  const barBtn = useRef<HTMLButtonElement>(null);

  const show = useCallback((t: ChatThread) => {
    keyRef.current = t.key;
    setThread(t);
    setPartial(t.running ? t.partial : "");
    setActivity(t.running ? t.activity : null);
    setStartedAt(Date.now() - t.elapsed_secs * 1000);
  }, []);

  // The check runs the claude CLI, so it waits until you first open Ask.
  // Each folder has its own account, so with folders the check is for the target.
  const shownPath = useRef(target);
  const checkReady = useCallback(
    () => api.chatStatus(path, folderId).then((r) => shownPath.current === target && setReady(r)).catch(() => setReady(null)),
    [path, folderId, target],
  );
  const setting = JSON.stringify(folders.map((f) => [f.id, f.claude]));
  const checked = useRef("");
  useEffect(() => {
    const now = started ? `${target}|${meeting?.folder}|${setting}` : "all";
    if (!open || checked.current === now) return;
    checked.current = now;
    setReady(null);
    checkReady();
  }, [open, checkReady, started, target, setting, meeting?.folder]);

  // What this panel shows now. A reply for another meeting, after a fast switch, is
  // dropped, so the panel never shows the previous meeting's thread.
  shownPath.current = target;
  useEffect(() => {
    let live = true;
    keyRef.current = null;
    setThread(null);
    setSendError(null);
    api
      .chatThread(path, folderId)
      .then((t) => live && show(t))
      .catch((e) => live && setSendError(errorText(e)));
    return () => {
      live = false;
    };
  }, [path, folderId, show]);

  useEffect(() => {
    if (open) input.current?.focus();
  }, [open, target]);

  // A click outside the sheet closes it, as a popover does. The sidebar and the toolbar
  // don't count: opening another meeting keeps the answer in view (D29).
  useEffect(() => {
    if (!open) return;
    const down = (e: MouseEvent) => {
      const t = e.target as Node;
      if (sheet.current?.contains(t) || barBtn.current?.contains(t)) return;
      if ((t as Element).closest?.(".content")) onClose();
    };
    window.addEventListener("mousedown", down);
    return () => window.removeEventListener("mousedown", down);
  }, [open, onClose]);

  useEffect(() => {
    const mine = (key: string) => key === keyRef.current;
    const subs = [
      on<{ key: string; text: string }>("chat-delta", (d) => {
        if (!mine(d.key)) return;
        streamSeq.current++;
        setPartial(d.text);
      }),
      on<{ key: string; text: string }>("chat-activity", (a) => {
        if (!mine(a.key)) return;
        streamSeq.current++;
        setActivity(a.text);
      }),
      on<ChatThread>("chat-done", (t) => {
        if (!mine(t.key)) return;
        doneSeq.current++;
        show(t);
      }),
    ];
    return () => subs.forEach((p) => p.then((u) => u()));
  }, [show]);

  const running = !!thread?.running;
  const messages = thread?.messages ?? [];
  useEffect(() => {
    const el = body.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [messages.length, partial, running, open]);

  const send = async (text: string) => {
    if (!text.trim() || running || notReady) return;
    setSendError(null);
    setDraft("");
    const seq = doneSeq.current;
    const streamed = streamSeq.current;
    const sentFor = target;
    try {
      const t = await api.chatSend(path, folderId, text);
      if (doneSeq.current !== seq || shownPath.current !== sentFor) return;
      if (streamSeq.current === streamed) show(t);
      else setThread(t);
    } catch (e) {
      if (shownPath.current !== sentFor) return;
      setDraft(text);
      setSendError(errorText(e));
      checkReady();
    }
  };

  const clear = async () => {
    const clearedFor = target;
    await api.chatClear(path, folderId).catch(() => {});
    if (thread && shownPath.current === clearedFor) show({ ...thread, messages: [], fresh_from: 0, session_id: null, running: false, partial: "", activity: null });
    input.current?.focus();
  };

  const notReady = ready && !ready.ready ? ready : null;
  // The folder rules out Claude. That is a choice, and signing in does not change it.
  const wall = notReady?.problem === "no-claude" || notReady?.problem === "account";
  const placeholder = about ? "Ask about this meeting" : folder ? `Ask about ${folder.name}` : "Ask about your meetings";
  const inputPlaceholder = wall ? "Claude can't read this" : notReady ? SIGN_IN_PLACEHOLDER : placeholder;

  const close = () => {
    onClose();
    requestAnimationFrame(() => barBtn.current?.focus());
  };

  if (!open) {
    if (!bar) return null;
    return (
      <button ref={barBtn} className="ask-bar" onClick={onOpen} title={`Ask Claude about your meetings (${keys("⌘J", "Ctrl+J")})`}>
        <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden><path d="M2.5 3.5h11v7h-6l-3 2.5v-2.5h-2z" stroke="currentColor" strokeWidth="1.5" strokeLinejoin="round" fill="none" /></svg>
        {running ? (
          <span className="ask-bar-text is-busy"><span className="spinner" aria-hidden />{partial.trim() ? "Writing an answer…" : "Thinking…"}</span>
        ) : (
          <span className={`ask-bar-text${draft.trim() ? " has-draft" : ""}`}>{draft.trim() || placeholder}</span>
        )}
        <kbd className="row-kbd">{keys("⌘J", "Ctrl+J")}</kbd>
      </button>
    );
  }

  return (
    <aside ref={sheet} className="ask" aria-label="Ask" onKeyDown={(e) => e.key === "Escape" && close()}>
      <header className="ask-head">
        <span className="ask-title">Ask</span>
        {meeting && (
          <div className="pill-switch ask-scope" role="radiogroup" aria-label="Ask about">
            <button role="radio" aria-checked={scope === "meeting"} onClick={() => onScope("meeting")}>This meeting</button>
            <button role="radio" aria-checked={scope === "all"} onClick={() => onScope("all")}>{started ? "A folder" : "All meetings"}</button>
          </div>
        )}
        {!about && answering.length > 0 && (
          <select className="field set-select ask-folder" aria-label="Folder to ask about" value={folderId ?? ""} onChange={(e) => setPicked(e.target.value)}>
            {answering.map((f) => <option key={f.id} value={f.id}>{f.name}</option>)}
          </select>
        )}
        <span className="toolbar-spacer" />
        {messages.length > 0 && !running && (
          <button className="link-btn" onClick={clear} title="Clear this conversation">Clear</button>
        )}
        <button className="icon-btn small" aria-label="Close Ask" title="Close (Esc)" onClick={close}>
          <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden><path d="M2.5 4.5L6 8l3.5-3.5" stroke="currentColor" strokeWidth="1.6" fill="none" strokeLinecap="round" strokeLinejoin="round" /></svg>
        </button>
      </header>

      <div className="ask-body" ref={body}>
        <p className="ask-about">{about ? <>About “{about.title}”</> : folder ? <>Across the meetings in “{folder.name}”{folder.claude && `, with ${folder.claude.email}`}</> : started ? "Choose a Claude account in the settings of a folder first." : "Across all your meetings"}</p>
        {notReady && (
          <div className="callout ask-setup" role="status">
            <Markdown source={notReady.message ?? ""} />
            {!wall && <p className="ask-engine">Ask always uses Claude Code. It ignores the summary engine in Settings.</p>}
            <button className="btn btn-quiet" onClick={checkReady}>Check again</button>
          </div>
        )}
        {thread && messages.length === 0 && !running && !notReady && (
          <div className="ask-suggest">
            {SUGGESTIONS[about ? "meeting" : "all"].map((s) => (
              <button key={s} className="ask-chip" onClick={() => send(s)}>{s}</button>
            ))}
          </div>
        )}
        {messages.map((m, i) => (
          <Fragment key={i}>
            <Turn message={m} onOpenMeeting={onOpenMeeting} />
            {i === (thread?.fresh_from ?? 0) - 1 && <p className="ask-cut">The folder changed here, or a meeting left it. Claude does not see what is above.</p>}
          </Fragment>
        ))}
        {running && <Pending text={partial} activity={activity} startedAt={startedAt} />}
        {sendError && !notReady && <div className="ask-error" role="alert"><Markdown source={sendError} /></div>}
      </div>

      <form className="ask-compose" onSubmit={(e) => { e.preventDefault(); send(draft); }}>
        <textarea
          ref={input}
          rows={1}
          value={draft}
          aria-label="Ask a question"
          placeholder={inputPlaceholder}
          disabled={!!notReady}
          onChange={(e) => {
            setDraft(e.target.value);
            e.target.style.height = "auto";
            e.target.style.height = `${Math.min(e.target.scrollHeight, 140)}px`;
          }}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
              e.preventDefault();
              send(draft);
            }
          }}
        />
        {running ? (
          <button type="button" className="btn btn-quiet" onClick={() => api.chatStop(path, folderId)}>Stop</button>
        ) : (
          <button type="submit" className="btn btn-primary" disabled={!draft.trim() || !!notReady}>Ask</button>
        )}
      </form>
    </aside>
  );
}

function Turn({ message: m, onOpenMeeting }: { message: ChatMessage; onOpenMeeting: (path: string) => void }) {
  if (m.role === "user") return <p className="ask-q">{m.text}</p>;
  const link: LinkHandler = (href) => {
    const name = decodeURIComponent(href).replace(/^\.\//, "");
    const hit = m.sources.find((s) => s.path === name || fileName(s.path) === name);
    return hit ? () => onOpenMeeting(hit.path) : null;
  };
  return (
    <div className="ask-a">
      {m.text.trim() && <Markdown source={m.text} onLink={link} />}
      {m.stopped && <p className="quiet-note">Stopped.</p>}
      {m.error && <div className="ask-error" role="alert"><Markdown source={m.error} /></div>}
      {m.sources.length > 0 && (
        <div className="ask-sources">
          <span>From</span>
          {m.sources.map((s) => (
            <button key={s.path} className="link-btn" onClick={() => onOpenMeeting(s.path)}>{s.title}</button>
          ))}
        </div>
      )}
    </div>
  );
}

/** The answer while it streams, with what Claude is doing and, after a while, how long. */
function Pending({ text, activity, startedAt }: { text: string; activity: string | null; startedAt: number }) {
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    const t = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(t);
  }, []);
  const secs = Math.max(0, Math.floor((now - startedAt) / 1000));
  return (
    <div className="ask-a ask-pending" aria-live="polite">
      {text.trim() && <Markdown source={text} />}
      <p className="ask-status">
        <span className="spinner" aria-hidden />
        {text.trim() ? "Writing…" : activity ?? "Thinking…"}
        {secs >= 10 && <span className="mono"> · {clock(secs)}</span>}
      </p>
      {secs >= 60 && <p className="quiet-note">This is taking a while. You can stop and ask a narrower question.</p>}
    </div>
  );
}
