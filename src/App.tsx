import { Suspense, lazy, useCallback, useEffect, useRef, useState } from "react";
import type { FirstCopy } from "./added";
import { api, errorText, on, type AppPrefs, type Boot, type CalendarOffer, type Job, type Kind, type LiveLine, type MeetingSummary, type MeetingsChanged, type RecorderView, type Settings, type Tick } from "./api";
import { openOffers } from "./calendars";
import { Sidebar } from "./components/Sidebar";
import { FoldersProvider, useFolders } from "./components/Folders";
import { ALL } from "./folders";
import { LiveView, liveDraft } from "./components/LiveView";
import { MeetingView } from "./components/MeetingView";
import { ProcessingView } from "./components/ProcessingView";
import { Home } from "./components/Home";
import { AskPanel, type AskScope } from "./components/AskPanel";
import { AddingNote, AddReportDialog, DropHint, useAddRecordings } from "./components/AddRecordings";
import { COMPACT_QUERY, OneColumnContext, oneColumnQuery, useMediaQuery } from "./components/Compact";
import { UpdateBanner } from "./components/Updates";
import { eventTime } from "./times";
import { clock, learnHome, meetingFileReady } from "./util";
import { FINISHING } from "./facts";
import { isActiveJob, jobSelection, listedJobs } from "./jobs";
import { useCues } from "./cues";
import { useMenu } from "./menu";
import type { Find } from "./find";
import { sizeForKey } from "./textSize";
import { APP_NAME, hasModKey, isWindows, keys } from "./platform";
import type { SectionId } from "./components/SettingsNav";

// Rarely shown, so loaded on first use instead of at startup (docs/perf.md).
const Onboarding = lazy(() => import("./components/Onboarding").then((m) => ({ default: m.Onboarding })));
const SettingsPage = lazy(() => import("./components/Settings").then((m) => ({ default: m.SettingsPage })));
const SettingsNav = lazy(() => import("./components/Settings").then((m) => ({ default: m.SettingsNav })));

export type Selection =
  | { type: "home" }
  | { type: "live" }
  | { type: "processing"; jobId: string; notes: string; title: string | null }
  /** `view` keeps the open view, with notes that are being typed, when the file moves. `find`
   * is the line of a search result, to show it (D121). */
  | { type: "meeting"; path: string; jobId?: string; view?: string; find?: Find };

export default function App() {
  const [boot, setBoot] = useState<Boot | null>(null);
  const [bootError, setBootError] = useState<string | null>(null);
  const [meetings, setMeetings] = useState<MeetingSummary[]>([]);
  /** The list was read once. Until then an empty list says nothing. */
  const [listRead, setListRead] = useState(false);
  const [jobs, setJobs] = useState<Job[]>([]);
  const [selection, setSelection] = useState<Selection>({ type: "home" });
  const [recorder, setRecorder] = useState<RecorderView | null>(null);
  const [lines, setLines] = useState<LiveLine[]>([]);
  const [tick, setTick] = useState<Tick>(NO_TICK);
  // Settings is a page over the current view. The selection stays as it was, so Back returns to it.
  const [settings, setSettings] = useState<SectionId | null>(null);
  const lastSection = useRef<SectionId>("general");
  if (settings) lastSection.current = settings;
  // While Reset runs, nothing may leave Settings or start a recording: reset deletes the
  // state a new recording writes (drafts/current.md) and then runs setup again.
  const [resetting, setResetting] = useState(false);
  const resettingRef = useRef(false);
  resettingRef.current = resetting;
  const onboardedRef = useRef(false);
  onboardedRef.current = !!boot?.onboarded;
  const [toast, setToast] = useState<{ text: string; tone: "info" | "error" } | null>(null);
  const [busy, setBusy] = useState(false);
  // A call that Margin offers to record. `app` is null when only a browser has the
  // microphone: Margin does not know that it is a call (D119).
  const [call, setCall] = useState<{ app: string | null } | null>(null);
  // The meetings that start now (calendar_watch.rs). Two can start at the same time.
  const [offers, setOffers] = useState<CalendarOffer[]>([]);
  // A recording that started another way (the menu bar, the notification) ends the offer.
  const isRecording = !!recorder?.recording;
  useEffect(() => {
    if (!isRecording) return;
    setOffers([]);
    setCall(null);
  }, [isRecording]);
  // An offer ends with its meeting. A click some hours later must not record as that meeting.
  useEffect(() => {
    if (offers.length === 0) return;
    const timer = window.setInterval(() => setOffers((was) => {
      const open = openOffers(was, Date.now() / 1000);
      return open.length === was.length ? was : open;
    }), 15_000);
    return () => window.clearInterval(timer);
  }, [offers]);
  const [person, setPerson] = useState<string | null>(null);
  const [askOpen, setAskOpen] = useState(false);
  const [askScope, setAskScope] = useState<AskScope>("meeting");
  // A wide window docks the sidebar, and ⌘\ hides it. A narrow one shows it as a drawer
  // over the notes (D51).
  const compact = useMediaQuery(COMPACT_QUERY);
  const [sidebarShown, setSidebarShown] = useState(() => readPref(SIDEBAR_PREF) !== "hidden");
  const [drawer, setDrawer] = useState(false);
  useEffect(() => writePref(SIDEBAR_PREF, sidebarShown ? null : "hidden"), [sidebarShown]);
  useEffect(() => { if (!compact) setDrawer(false); }, [compact]);
  const oneColumn = useMediaQuery(oneColumnQuery(!compact && sidebarShown));
  useCues(boot?.prefs.sound_cues ?? false);
  const jobsRef = useRef<Job[]>([]);
  jobsRef.current = jobs;
  const selectionRef = useRef(selection);
  selectionRef.current = selection;
  const recorderRef = useRef<RecorderView | null>(null);

  const notify = useCallback((text: string, tone: "info" | "error" = "info") => {
    setToast({ text, tone });
    window.setTimeout(() => setToast((t) => (t?.text === text ? null : t)), tone === "error" ? 6000 : 4000);
  }, []);
  const dismissToast = useCallback((text: string) => setToast((t) => (t?.text === text ? null : t)), []);
  // An error belongs to the screen it came from: moving to another view or Settings section
  // closes it, so it never shows up next to something unrelated.
  useEffect(() => {
    setToast((t) => (t?.tone === "error" ? null : t));
  }, [selection, settings]);

  // Focus, saves and finished jobs all refresh the list. Most refreshes change nothing, and
  // then the sidebar is left alone.
  const lastList = useRef("");
  const refreshMeetings = useCallback(
    () =>
      api
        .listMeetings()
        .then((list) => {
          const json = JSON.stringify(list);
          if (json === lastList.current) return;
          lastList.current = json;
          setMeetings(list);
        })
        .catch(() => {})
        .finally(() => setListRead(true)),
    [],
  );

  const reboot = useCallback(() => {
    // The home folder is learned first, so no screen shows an absolute path before `~` is known.
    api
      .folderChoices()
      .then((c) => learnHome(c.default_dir), () => {})
      .then(() => api.boot())
      .then((b) => {
        setBoot(b);
        recorderRef.current = b.recorder;
        setRecorder(b.recorder);
        setLines(b.recorder.lines);
        if (b.recorder.recording) setSelection({ type: "live" });
      })
      .catch((e) => setBootError(errorText(e)));
  }, []);

  useEffect(() => {
    reboot();
    refreshMeetings();
    api.listJobs().then(setJobs).catch(() => {});
    let moved = 0;
    const subs = [
      on<RecorderView>("recorder", (v) => {
        // A new recording (or one started from the menu bar) takes over the window. Later
        // updates, such as a title change, must not pull you back from another meeting.
        if (v.recording && !recorderRef.current?.recording) {
          setLines(v.lines);
          setTick(NO_TICK);
          setSelection({ type: "live" });
          if (!resettingRef.current) {
            blurSettingsField();
            setSettings(null);
          }
        }
        recorderRef.current = v;
        setRecorder(v);
      }),
      on<LiveLine[]>("live-lines", (l) =>
        setLines((prev) => {
          // Line numbers only grow, so anything at or below the last one is a repeat.
          const last = prev.length ? prev[prev.length - 1].line : 0;
          const fresh = l.filter((x) => x.line > last);
          return fresh.length ? [...prev, ...fresh] : prev;
        }),
      ),
      on<Tick>("recorder-tick", setTick),
      on<Job[]>("jobs", setJobs),
      // A summary changes the list's snippet, and can give an untitled meeting its title (D59).
      on<{ path: string; running: boolean }>("summary-status", (e) => !e.running && refreshMeetings()),
      // Another app changed the meetings folder (D211). The open meeting reads its own file
      // again, or asks first (MeetingView). One that is gone closes.
      on<MeetingsChanged>("meetings-changed", ({ removed }) => {
        refreshMeetings();
        const sel = selectionRef.current;
        if (sel.type === "meeting" && removed.includes(sel.path)) setSelection({ type: "home" });
      }),
      on<{ job_id: string; path: string }>("meeting-ready", ({ job_id, path }) => {
        refreshMeetings();
        const sel = selectionRef.current;
        const following = (sel.type === "processing" || sel.type === "meeting") && sel.jobId === job_id;
        if (following && !(sel.type === "meeting" && sel.path === path)) setSelection({ type: "meeting", path, jobId: job_id });
      }),
      on<{ from: string; to: string }>("meeting-moved", ({ from, to }) => {
        setSelection((s) => (s.type === "meeting" && s.path === from ? { ...s, path: to, view: s.view ?? s.path } : s));
        // Many meetings can move at once. The list is read when they are done.
        window.clearTimeout(moved);
        moved = window.setTimeout(refreshMeetings, 150);
      }),
      on<string>("error-toast", (t) => notify(t, "error")),
      on<string>("recording-ended", (t) => notify(t)),
      on<string | null>("call-detected", (app) => setCall(app ? { app } : null)),
      on("browser-mic", () => setCall({ app: null })),
      on<CalendarOffer[]>("calendar-upcoming", (now) => {
        // One question for one meeting. The offer of the calendar has the title and the folder.
        setCall(null);
        setOffers((was) => [...openOffers(was, Date.now() / 1000), ...now].slice(-3));
      }),
      // The menu bar's recent meetings and a click on a "meeting ready" notification.
      on<string>("open-meeting", (path) => {
        if (resettingRef.current) return;
        setSelection({ type: "meeting", path });
        blurSettingsField();
        setSettings(null);
      }),
      // A click on a "couldn't process" notification: the failed job, with its reason. The job
      // can be missing from the list at a cold start, so the list is read again first.
      on<string>("open-job", async (id) => {
        if (resettingRef.current) return;
        let job = jobsRef.current.find((j) => j.id === id);
        if (!job) {
          const list = await api.listJobs().catch(() => null);
          if (list) {
            setJobs(list);
            job = list.find((j) => j.id === id);
          }
        }
        if (!job) return;
        setSelection(jobSelection(job));
        blurSettingsField();
        setSettings(null);
      }),
      // The menu bar's "Settings…": the same as ⌘,.
      // Setup has no Settings yet, so the item waits until it is done.
      on<null>("open-settings", () => onboardedRef.current && setSettings((now) => now ?? sectionToOpen())),
      on<AppPrefs>("app-prefs", (prefs) => setBoot((b) => b && { ...b, prefs })),
      // A click on the recording chip: back to the live notes, with the caret in them.
      on<null>("open-live", () => {
        if (resettingRef.current || !recorderRef.current?.recording) return;
        setSelection({ type: "live" });
        blurSettingsField();
        setSettings(null);
        requestAnimationFrame(() => requestAnimationFrame(() => focusNotesEnd()));
      }),
      // However a recording ended (Stop here, the menu bar, auto-stop), follow it to its
      // processing view if you were looking at it.
      on<{ job_id: string; title: string | null; notes: string }>("recording-stopped", ({ job_id, title, notes }) => {
        liveDraft.session = liveDraft.notes = liveDraft.title = null;
        if (selectionRef.current.type === "live") setSelection({ type: "processing", jobId: job_id, notes, title });
      }),
    ];
    const onFocus = () => refreshMeetings();
    window.addEventListener("focus", onFocus);
    return () => {
      subs.forEach((p) => p.then((u) => u()));
      window.removeEventListener("focus", onFocus);
      window.clearTimeout(moved);
    };
  }, [reboot, refreshMeetings, notify]);

  // A processing view becomes the meeting as soon as core has written the file (D42).
  useEffect(() => {
    if (selection.type !== "processing") return;
    const job = jobs.find((j) => j.id === selection.jobId);
    if (job && meetingFileReady(job)) {
      setSelection({ type: "meeting", path: job.output_path, jobId: job.id });
      refreshMeetings();
    }
  }, [jobs, selection, refreshMeetings]);

  const goHome = useCallback(() => {
    setSelection({ type: "home" });
    refreshMeetings();
  }, [refreshMeetings]);
  // A conflict copy resolved in the meeting view opens the meeting that stays (D212).
  const showMeeting = useCallback((path: string) => {
    setSelection({ type: "meeting", path });
    refreshMeetings();
  }, [refreshMeetings]);
  // Stable, because Sidebar is memoised against the ticking clock. In a narrow window a
  // pick in the drawer also closes it, so the meeting shows.
  const select = useCallback((s: Selection) => {
    setSelection(s);
    setDrawer(false);
  }, []);
  /** The home page of the place that the sidebar shows (D140). Not from Reset, which runs in
   * Settings. */
  const openHome = useCallback((searching = false) => {
    if (resettingRef.current) return;
    goHome();
    blurSettingsField();
    setSettings(null);
    if (!searching) setDrawer(false);
  }, [goHome]);
  // The width is read at the click, not from state: just after a resize, state can lag.
  const toggleSidebar = useCallback(() => (narrowNow() ? setDrawer((d) => !d) : setSidebarShown((v) => !v)), []);
  const showSidebar = useCallback(() => (narrowNow() ? setDrawer(true) : setSidebarShown(true)), []);
  // In a narrow window the list is behind the page, so a click on a person opens it.
  const showPerson = useCallback((name: string) => {
    setPerson(name);
    if (narrowNow()) setDrawer(true);
  }, []);
  // A job that was just queued can be missing from the list, so the view starts with its id.
  const followJob = useCallback((jobId: string) => {
    select({ type: "processing", jobId, notes: "", title: null });
    blurSettingsField();
    setSettings(null);
    api.listJobs().then(setJobs).catch(() => {});
  }, [select]);
  /** Open a recording that Margin has: its meeting, or its job while there is no file. */
  const openCopy = useCallback((copy: FirstCopy) => {
    if (!copy.path) return followJob(copy.job_id);
    select({ type: "meeting", path: copy.path });
    blurSettingsField();
    setSettings(null);
  }, [select, followJob]);
  const onSettings = useCallback((settings: Settings) => {
    setBoot((b) => b && { ...b, settings });
    refreshMeetings();
  }, [refreshMeetings]);
  const adder = useAddRecordings({
    enabled: !!boot?.onboarded && !resetting,
    notify,
    // During a recording the live notes stay in front.
    onFollow: (id) => (recorderRef.current?.recording ? notify("Recording added.") : followJob(id)),
  });
  const openAsk = useCallback(() => setAskOpen(true), []);
  const closeAsk = useCallback(() => setAskOpen(false), []);
  // ⌘, opens the section you were on last, as System Settings does. A deep link (a
  // permission error, say) picks one. While you record, Settings opens on Recording: the
  // microphone and the call are what you came to look at.
  const sectionToOpen = (): SectionId => (recorderRef.current?.recording ? "recording" : lastSection.current);
  const openSettings = useCallback((section?: SectionId) => {
    setDrawer(false);
    setSettings((now) => section ?? now ?? sectionToOpen());
  }, []);
  const closeSettings = useCallback(() => {
    if (resettingRef.current) return;
    blurSettingsField();
    setSettings(null);
  }, []);

  const start = async (kind: Kind, offer?: CalendarOffer) => {
    setBusy(true);
    setCall(null);
    setOffers([]);
    try {
      const v = offer ? await api.startCalendarNotes(offer) : await api.startRecording(kind);
      // The events of this recording can be here before the answer, and they know more: the
      // question about the calendar, and the first lines.
      if (recorderRef.current?.started_at !== v.started_at) {
        recorderRef.current = v;
        setRecorder(v);
        setLines([]);
        setTick(NO_TICK);
      }
      setSelection({ type: "live" });
      blurSettingsField();
      setSettings(null);
    } catch (e) {
      notify(errorText(e), "error");
    } finally {
      setBusy(false);
    }
  };

  const stop = async () => {
    setBusy(true);
    // Only this recording's draft: liveDraft could be from a view that never mounted.
    const mine = liveDraft.session === recorder?.started_at;
    try {
      // Navigation happens on the "recording-stopped" event.
      await api.stopRecording(mine ? liveDraft.notes : null, mine ? liveDraft.title : null);
    } catch (e) {
      // Auto-stop got there first; its event takes over.
      if (errorText(e) !== "Already stopping.") notify(errorText(e), "error");
    } finally {
      setBusy(false);
    }
  };

  const holdOrResume = () =>
    api.holdRecording(!recorder?.held).then(setRecorder).catch((e) => notify(errorText(e), "error"));
  const muteOrUnmute = () =>
    api.setMicMuted(!recorder?.muted).then(setRecorder).catch((e) => notify(errorText(e), "error"));
  const snap = () =>
    api.snapScreen()
      .then((s) => notify(`Snapped ${s.app || "the screen"}. It goes under Screens in the meeting, and stays on this Mac.`))
      .catch((e) => notify(errorText(e), "error"));

  if (bootError) return <div className="fatal">{APP_NAME} couldn't start: {bootError}</div>;
  if (!boot) return <div className="splash" />;
  if (!boot.onboarded) {
    return (
      <Suspense fallback={<div className="splash" />}>
        <Onboarding initial={boot.settings} onDone={() => { reboot(); refreshMeetings(); }} />
      </Suspense>
    );
  }

  const recording = !!recorder?.recording;
  const openMeeting = selection.type === "meeting" ? meetings.find((m) => m.path === selection.path) : undefined;
  const showOffer = offers.length > 0 && !recording;
  const showCall = !!call && !showOffer && !recording;
  const active = jobs.filter(isActiveJob);
  const listed = listedJobs(jobs);
  const finishing = selection.type === "meeting" ? active.find((j) => j.output_path === selection.path) ?? null : null;
  // Settings brings its own nav, so the sidebar state applies only outside it.
  const sidebarHidden = !settings && (compact || !sidebarShown);
  const drawerOpen = !settings && compact && drawer;
  // The Ask bar sits under the meeting and the home page. While you record or wait for
  // processing, nothing covers the notes; ⌘J still opens Ask.
  const askBar = !settings && (selection.type === "meeting" || selection.type === "home" || (selection.type === "live" && !recording));
  const shellClass = [
    "shell",
    recording && "is-recording",
    settings && "is-settings",
    compact && "is-compact",
    sidebarHidden && "sidebar-hidden",
    drawerOpen && "drawer-open",
    askBar && "has-ask-bar",
  ].filter(Boolean).join(" ");

  return (
    <OneColumnContext.Provider value={oneColumn}>
    <FoldersProvider root={boot.settings.output_dir} meetings={meetings} refresh={refreshMeetings} notify={notify}>
    <div className={shellClass}>
      {!settings && (
        <button
          className="icon-btn sidebar-toggle"
          aria-label={sidebarHidden && !drawerOpen ? "Show sidebar" : "Hide sidebar"}
          aria-expanded={!sidebarHidden || drawerOpen}
          title={`${sidebarHidden && !drawerOpen ? "Show" : "Hide"} sidebar (${keys("⌘\\", "Ctrl+\\")})`}
          onClick={toggleSidebar}
        >
          <svg width="17" height="17" viewBox="0 0 20 20" aria-hidden><rect x="2.5" y="3.5" width="15" height="13" rx="2.5" stroke="currentColor" strokeWidth="1.5" fill="none" /><path d="M7.5 3.5v13" stroke="currentColor" strokeWidth="1.5" /></svg>
        </button>
      )}
      {!settings && (
        <button
          className="icon-btn notepad-toggle"
          aria-label="Notepad view"
          aria-pressed={compact}
          title={compact ? `Leave the notepad view (${keys("⌘⇧N", "Ctrl+Shift+N")})` : `Notepad view: a narrow window beside your call (${keys("⌘⇧N", "Ctrl+Shift+N")})`}
          onClick={() => api.toggleNotepad().catch((e) => notify(errorText(e), "error"))}
        >
          <svg width="17" height="17" viewBox="0 0 20 20" aria-hidden><rect x="5.5" y="2.5" width="9" height="15" rx="2" stroke="currentColor" strokeWidth="1.5" fill="none" /><path d="M8 7h4M8 10.5h4" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" /></svg>
        </button>
      )}
      {drawerOpen && <div className="drawer-scrim" onClick={() => setDrawer(false)} aria-hidden />}
      {settings && (
        <Suspense fallback={<aside className="sidebar set-nav" />}>
          <SettingsNav section={settings} onSection={setSettings} onBack={closeSettings} />
        </Suspense>
      )}
      {/* Kept mounted under Settings, so search, scroll and an open meeting are as you left them. */}
      <Sidebar
        meetings={meetings}
        jobs={listed}
        selection={selection}
        recording={recording}
        recordingTitle={recorder?.title ?? null}
        held={!!recorder?.held}
        elapsed={tick.elapsed_secs}
        onSelect={select}
        onHome={openHome}
        person={person}
        onPerson={setPerson}
      />
      <main className="pane">
        <header className="toolbar" data-tauri-drag-region>
          <div className="toolbar-spacer" data-tauri-drag-region />
          {/* One banner at a time. A calendar event is often the call that Margin also detects. */}
          {showOffer && (
            <div className="call-banner call-offers" role="status">
              {offers.map((o) => (
                <span className="call-offer" key={o.id}>
                  <span className="call-title" title={o.title}>{o.title}</span>
                  {eventTime(o.start) && <span className="banner-time">{eventTime(o.start)}</span>}
                  <button className="link-btn" aria-label={`Record call: ${o.title}`} onClick={() => start("call", o)}>Record call</button>
                </span>
              ))}
              <button className="icon-btn small" aria-label="Dismiss" onClick={() => setOffers([])}>×</button>
            </div>
          )}
          {showCall && (
            <div className="call-banner" role="status">
              <span>{call.app ? `${call.app} looks active.` : "Your browser is using the microphone."}</span>
              <button className="link-btn" onClick={() => start("call")}>{call.app ? "Record this call" : "Record"}</button>
              <button className="icon-btn small" aria-label="Dismiss" onClick={() => setCall(null)}>×</button>
            </div>
          )}
          {!showOffer && !showCall && <UpdateBanner recording={recording} notify={notify} />}
          {recording ? (
            <div className={`rec-control${recorder?.held ? " held" : ""}`}>
              <span className="rec-dot" aria-hidden />
              {recorder?.held
                ? <span className="rec-label" role="status">On hold</span>
                : settings && <span className="rec-label">Recording</span>}
              <span className="rec-time mono">{clock(tick.elapsed_secs)}</span>
              {!recorder?.stopping && (
                <>
                  <button
                    className="icon-btn"
                    aria-label="Hold recording"
                    aria-pressed={!!recorder?.held}
                    title={recorder?.held ? "Resume. Margin records again." : "Hold. Nothing is recorded until you resume."}
                    onClick={holdOrResume}
                  >
                    <svg width="17" height="17" viewBox="0 0 20 20" aria-hidden>
                      {recorder?.held
                        ? <path d="M6.5 4.5v11l9-5.5z" fill="currentColor" />
                        : <path d="M7 4.5v11M13 4.5v11" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" />}
                    </svg>
                  </button>
                  {recorder?.kind === "call" && (
                    <button
                      className={`icon-btn${recorder.muted ? " muted" : ""}`}
                      aria-label="Mute your microphone"
                      aria-pressed={recorder.muted}
                      title={recorder.muted ? "Unmute. Your microphone is muted." : "Mute your microphone. The call audio is still recorded."}
                      onClick={muteOrUnmute}
                    >
                      <svg width="17" height="17" viewBox="0 0 20 20" aria-hidden>
                        <path d="M10 2.5a2.8 2.8 0 0 0-2.8 2.8v4.4a2.8 2.8 0 0 0 5.6 0V5.3A2.8 2.8 0 0 0 10 2.5Z M4.8 9.6a5.2 5.2 0 0 0 10.4 0 M10 14.8v2.7" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
                        {recorder.muted && <path d="M3 3l14 14" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />}
                      </svg>
                    </button>
                  )}
                  {!isWindows && <button
                    className="icon-btn"
                    aria-label="Snap the shared screen"
                    title={recorder?.held ? "Resume to snap the screen" : "Snap the front window for this meeting"}
                    disabled={!!recorder?.held}
                    onClick={snap}
                  >
                    <svg width="17" height="17" viewBox="0 0 20 20" aria-hidden>
                      <path d="M3 6.5h2.8l1.5-2.2h5.4l1.5 2.2H17v9H3z" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinejoin="round" />
                      <circle cx="10" cy="10.8" r="2.6" fill="none" stroke="currentColor" strokeWidth="1.6" />
                    </svg>
                  </button>}
                </>
              )}
              {boot.prefs.recording_chip && !recorder?.stopping && (
                <button
                  className="icon-btn shrink-btn"
                  aria-label="Shrink to the recording chip"
                  title={`Shrink to the recording chip. ${APP_NAME} keeps recording.`}
                  onClick={() => api.shrinkToChip().catch((e) => notify(errorText(e), "error"))}
                >
                  <svg width="17" height="17" viewBox="0 0 20 20" aria-hidden><rect x="2.5" y="3.5" width="15" height="13" rx="2.5" stroke="currentColor" strokeWidth="1.5" fill="none" /><rect x="11" y="8.5" width="6.5" height="3.5" rx="1.75" fill="currentColor" /></svg>
                </button>
              )}
              <button className="btn btn-stop" onClick={stop} disabled={busy || recorder?.stopping} title={recorder?.finishing ? FINISHING : undefined}>
                {recorder?.finishing ? "Finishing…" : busy || recorder?.stopping ? "Saving…" : "Stop"}
              </button>
            </div>
          ) : (
            <RecordButton busy={busy} onStart={start} onAdd={adder.choose} />
          )}
          <button className="icon-btn" title={settings ? "Back (Esc)" : `Settings (${keys("⌘,", "Ctrl+,")})`} aria-label="Settings" aria-pressed={!!settings} onClick={() => (settings ? closeSettings() : openSettings())}>
            {/* The gear's teeth span y 1.5 to 16.5: the view box moves it down 1 unit, onto the centre line. */}
            <svg width="17" height="17" viewBox="0 -1 20 20" aria-hidden><path fill="currentColor" d="M11.4 1.5l.5 2.3c.5.2 1 .5 1.4.8l2.2-.8 1.4 2.4-1.7 1.6c.1.5.1 1.1 0 1.6l1.7 1.6-1.4 2.4-2.2-.8c-.4.3-.9.6-1.4.8l-.5 2.3H8.6l-.5-2.3c-.5-.2-1-.5-1.4-.8l-2.2.8-1.4-2.4 1.7-1.6a4 4 0 010-1.6L3.1 6.2l1.4-2.4 2.2.8c.4-.3.9-.6 1.4-.8l.5-2.3h2.8zM10 7a3 3 0 100 6 3 3 0 000-6z" /></svg>
          </button>
        </header>
        <section className="content">
          {settings && (
            <Suspense fallback={<div className="page page-settings" />}>
              <SettingsPage
                boot={boot}
                section={settings}
                onBack={closeSettings}
                onSaved={onSettings}
                onResetBusy={setResetting}
                onReset={() => { setResetting(false); lastSection.current = "general"; setSettings(null); setAskOpen(false); setSelection({ type: "home" }); lastList.current = ""; setMeetings([]); reboot(); }}
                notify={notify}
                dismissToast={dismissToast}
              />
            </Suspense>
          )}
          {selection.type === "live" && recorder?.recording && (
            <LiveView notify={notify} recorder={recorder} lines={lines} tick={tick} active={!settings} onChangeMic={() => openSettings("recording")} />
          )}
          {selection.type === "processing" && (
            <ProcessingView
              key={selection.jobId}
              jobId={selection.jobId}
              job={jobs.find((j) => j.id === selection.jobId) ?? null}
              notes={selection.notes || jobs.find((j) => j.id === selection.jobId)?.draft || ""}
              title={selection.title}
              onOpen={(path) => setSelection({ type: "meeting", path })}
              onSettings={openSettings}
              onRetry={(id) => api.retryJob(id).catch((e) => notify(errorText(e), "error"))}
              onDismiss={(id) =>
                api
                  .dismissJob(id)
                  .then(() => api.listJobs().then(setJobs))
                  .then(goHome)
                  .catch((e) => notify(errorText(e), "error"))
              }
            />
          )}
          {selection.type === "meeting" && (
            <MeetingView
              key={selection.view ?? selection.path}
              path={selection.path}
              notify={notify}
              onChanged={refreshMeetings}
              onDeleted={goHome}
              onOpen={showMeeting}
              onOpenCopy={openCopy}
              job={finishing}
              onPerson={showPerson}
              userName={boot.settings.user_name}
              find={selection.find}
              onWords={(vocabulary) => setBoot((b) => b && { ...b, settings: { ...b.settings, vocabulary } })}
            />
          )}
          {(selection.type === "home" || (selection.type === "live" && !recorder?.recording)) && (
            <Home
              meetings={meetings}
              read={listRead}
              jobs={jobs}
              onOpen={select}
              settings={boot.settings}
              onSettings={onSettings}
              onMade={openCopy}
              notify={notify}
              onStart={start}
              offers={offers}
              onAdd={adder.choose}
              busy={busy}
              recording={recording}
            />
          )}
          <AskPanel
            meeting={openMeeting ? { path: openMeeting.path, title: openMeeting.title, folder: openMeeting.folder } : null}
            scope={askScope}
            onScope={setAskScope}
            onOpenMeeting={(path) => setSelection({ type: "meeting", path })}
            open={askOpen}
            onOpen={openAsk}
            onClose={closeAsk}
            bar={askBar}
          />
        </section>
      </main>
      {adder.dropping && <DropHint />}
      {adder.adding > 0 && !toast && <AddingNote count={adder.adding} />}
      {adder.report && (
        <AddReportDialog
          report={adder.report}
          onClose={adder.dismiss}
          onOpen={(first) => {
            adder.dismiss();
            openCopy(first);
          }}
        />
      )}
      {toast && (
        <div className={`toast toast-${toast.tone}`} role="status" onClick={() => setToast(null)}>
          {toast.text}
          {/* Permission errors name System Settings; Margin's own page shows the state and the way there. */}
          {toast.tone === "error" && /Privacy & Security/i.test(toast.text) && (
            <button className="toast-action" onClick={() => openSettings("permissions")}>Open Permissions</button>
          )}
        </div>
      )}
      <KeyboardShortcuts
        onTextSize={(key) => {
          const size = sizeForKey(key, boot.prefs.text_size ?? 100);
          if (size === null) return false;
          const prefs = { ...boot.prefs, text_size: size };
          // Set at once, so the next key press steps from here.
          setBoot({ ...boot, prefs });
          api.saveAppPrefs(prefs).catch((e) => notify(errorText(e), "error"));
          notify(`Text size ${size}%`);
          return true;
        }}
        onSettings={openSettings}
        onStart={start}
        canStart={!recording && !busy && !resetting}
        onAsk={() => {
          if (resettingRef.current) return;
          // From Settings, ⌘J goes back and opens Ask rather than toggling it out of sight.
          setAskOpen((o) => !o || !!settings);
          closeSettings();
        }}
        onSearch={() => {
          closeSettings();
          showSidebar();
        }}
        onSidebar={() => !settings && toggleSidebar()}
        onHome={openHome}
      />
    </div>
    </FoldersProvider>
    </OneColumnContext.Provider>
  );
}

const NO_TICK: Tick = { elapsed_secs: 0, level: 0, sides: null, capture_dead: false };
const SIDEBAR_PREF = "margin.sidebar";
const narrowNow = () => window.matchMedia(COMPACT_QUERY).matches;

/** A per-window view preference. Storage can fail (a private profile, say); then the
 * default applies. */
function readPref(key: string) {
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}
function writePref(key: string, value: string | null) {
  try {
    if (value === null) window.localStorage.removeItem(key);
    else window.localStorage.setItem(key, value);
  } catch {
    // Not saved: the next launch shows the sidebar.
  }
}

function RecordButton({ busy, onStart, onAdd }: { busy: boolean; onStart: (k: Kind) => void; onAdd: () => void }) {
  const [open, setOpen] = useMenu();
  return (
    <div className="split">
      <button className="btn btn-primary split-main" disabled={busy} onClick={() => onStart("call")} title={`Records your mic and the other people on the call (${keys("⌘⇧R", "Ctrl+Shift+R")})`}>
        Record call
      </button>
      <button
        className="btn btn-primary split-more"
        aria-label="More recording options"
        aria-expanded={open}
        disabled={busy}
        onClick={(e) => { e.stopPropagation(); setOpen((o) => !o); }}
      >
        <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden><path d="M2 3.5l3 3 3-3" stroke="currentColor" strokeWidth="1.5" fill="none" /></svg>
      </button>
      {open && (
        <div className="menu" role="menu">
          <button role="menuitem" onClick={() => onStart("call")}>
            <strong>Call</strong>
            <span>Zoom, Meet, Teams: your mic and the other people</span>
          </button>
          <button role="menuitem" onClick={() => onStart("in-person")}>
            <strong>In person</strong>
            <span>Mic only, for a meeting in the room</span>
          </button>
          <button role="menuitem" onClick={onAdd}>
            <strong>Add a recording…</strong>
            <span>An audio file, for example from your phone</span>
          </button>
        </div>
      )}
    </div>
  );
}

/** In-window shortcuts: ⌘, settings, ⌘F search, ⌘J Ask, ⌘\ sidebar, ⌘⇧R record a call,
 * ⌘⇧I record in person, ⌘⇧H the home page of All meetings. On Windows the modifier is Ctrl,
 * and Ctrl+Shift+N switches the notepad view. On macOS the app menu has ⌘⇧N. */
function KeyboardShortcuts({ onSettings, onStart, canStart, onAsk, onSearch, onSidebar, onHome, onTextSize }: { onSettings: () => void; onStart: (k: Kind) => void; canStart: boolean; onAsk: () => void; onSearch: () => void; onSidebar: () => void; onHome: () => void; onTextSize: (key: string) => boolean }) {
  const { setPlace } = useFolders();
  useEffect(() => {
    const h = (e: KeyboardEvent) => {
      if (!hasModKey(e)) return;
      const key = e.key.toLowerCase();
      // Plus, minus and 0 change the text size, as in a browser.
      if (onTextSize(key)) {
        e.preventDefault();
      } else if (key === ",") {
        e.preventDefault();
        onSettings();
      } else if (key === "f" && !e.shiftKey) {
        e.preventDefault();
        onSearch();
        // After Settings has gone, so the search field is visible and can take focus.
        requestAnimationFrame(() => document.querySelector<HTMLInputElement>(".search input")?.focus());
      } else if (key === "j" && !e.shiftKey) {
        e.preventDefault();
        onAsk();
      } else if (key === "\\" && !e.shiftKey) {
        e.preventDefault();
        onSidebar();
      } else if (key === "h" && e.shiftKey) {
        e.preventDefault();
        setPlace(ALL);
        onHome();
      } else if (e.shiftKey && (key === "r" || key === "i") && canStart) {
        e.preventDefault();
        onStart(key === "r" ? "call" : "in-person");
      } else if (isWindows && e.shiftKey && key === "n") {
        e.preventDefault();
        api.toggleNotepad().catch(() => {});
      }
    };
    window.addEventListener("keydown", h);
    return () => window.removeEventListener("keydown", h);
  }, [onSettings, onStart, canStart, onAsk, onSearch, onSidebar, onHome, setPlace, onTextSize]);
  return null;
}

/** The caret at the end of the live notes, as if you had clicked after the last word. */
function focusNotesEnd() {
  const el = document.querySelector<HTMLTextAreaElement>(".page-live textarea[aria-label='Your notes']");
  if (!el) return;
  el.focus();
  el.setSelectionRange(el.value.length, el.value.length);
}

/** Leaving Settings unmounts a focused field without a blur, so its save-on-blur would never
 * run (React ignores events during a commit). Blur it first, while its handlers still work. */
function blurSettingsField() {
  const focused = document.activeElement;
  if (focused instanceof HTMLElement && focused.closest(".page-settings")) focused.blur();
}
