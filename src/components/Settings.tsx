import { useEffect, useRef, useState } from "react";
import { api, errorText, type AppPrefs, type Backends, type Boot, type Permissions, type Settings, type SettingsOptions, type Voice } from "../api";
import { withoutPatch } from "../util";
import { isWindows } from "../platform";
import type { SectionId } from "./SettingsNav";
import { ResetDialog } from "./ResetDialog";
import { CalendarSection } from "./Calendars";
import { GeneralSection, KnowledgeSection, RecordingSection, SummariesSection, TranscriptionSection } from "./SettingsSections";
import { PhoneSection } from "./PhoneRecordings";
import { AboutSection, IntegrationsSection, PermissionsSection, ResetSection, UpdatesSection, VoicesSection } from "./SettingsMore";

export { SettingsNav } from "./SettingsNav";

/** Settings stored outside config.toml. A save sends them only when they changed. */
const EXTRA_KEYS = ["vocabulary", "summary_instructions", "open_at_login"] as const;
const NO_OPTIONS: SettingsOptions = { languages: [], input_devices: [], silence_stop_minutes: [], keep_audio_days: [], local_audio_dir: "" };

export type Notify = (t: string, tone?: "info" | "error") => void;

interface Props {
  boot: Boot;
  section: SectionId;
  onBack: () => void;
  onSaved: (s: Settings) => void;
  onReset: () => void;
  onResetBusy: (busy: boolean) => void;
  notify: Notify;
  dismissToast: (text: string) => void;
}

/** The Settings page: one section at a time, all sharing one settings state and save queue. */
export function SettingsPage({ boot, section, onBack, onSaved, onReset, onResetBusy, notify, dismissToast }: Props) {
  const ctx = useSettingsState(boot, onSaved, notify, dismissToast);
  const [resetOpen, setResetOpen] = useState(false);
  // WebKit doesn't focus a clicked button, so the opener comes from the click itself.
  const resetOpener = useRef<HTMLElement | null>(null);
  const cancelReset = () => {
    setResetOpen(false);
    resetOpener.current?.focus();
  };
  const scroller = useRef<HTMLDivElement>(null);
  useEscape(onBack, resetOpen);
  // The braces matter. A new Chromium, and so WebView2, gives a Promise from scrollTo.
  // React takes what an effect gives back as its cleanup, and a Promise is not a function.
  useEffect(() => {
    scroller.current?.scrollTo(0, 0);
  }, [section]);

  const openReset = (from: HTMLElement) => {
    resetOpener.current = from;
    setResetOpen(true);
  };
  const view = { ...ctx, boot, notify, openReset };
  return (
    <div className="page page-settings" role="region" aria-label="Settings" ref={scroller}>
      {/* The drop-downs need their choices, so the body waits for them (a few ms). */}
      {ctx.options && (
        <div className="set-inner" key={section}>
          {section === "general" && <GeneralSection {...view} />}
          {section === "recording" && <RecordingSection {...view} />}
          {section === "calendar" && <CalendarSection {...view} />}
          {section === "phone" && <PhoneSection {...view} />}
          {section === "transcription" && <TranscriptionSection {...view} />}
          {section === "summaries" && <SummariesSection {...view} />}
          {section === "knowledge" && <KnowledgeSection {...view} />}
          {section === "voices" && <VoicesSection {...view} />}
          {section === "permissions" && <PermissionsSection {...view} />}
          {section === "integrations" && <IntegrationsSection {...view} />}
          {section === "updates" && <UpdatesSection {...view} />}
          {section === "about" && <AboutSection {...view} />}
          {section === "reset" && <ResetSection {...view} />}
        </div>
      )}
      {resetOpen && <ResetDialog onCancel={cancelReset} onDone={onReset} onBusy={onResetBusy} notify={notify} />}
    </div>
  );
}

export type SettingsView = ReturnType<typeof useSettingsState> & { boot: Boot; notify: Notify; openReset: (from: HTMLElement) => void };

/** Everything the sections read and change, loaded once when Settings opens. */
function useSettingsState(boot: Boot, onSaved: (s: Settings) => void, notify: Notify, dismissToast: (text: string) => void) {
  const [s, setS] = useState<Settings>(boot.settings);
  const [backends, setBackends] = useState<Backends | null>(null);
  const [perms, setPerms] = useState<Permissions | null>(null);
  const [voices, setVoices] = useState<Voice[]>([]);
  const [options, setOptions] = useState<SettingsOptions | null>(null);
  const [prefs, setPrefs] = useState<AppPrefs>(boot.prefs);
  const prefsWaiting = useRef(0);
  // The keys of the text size change the prefs while this page is open (D126). While a change
  // is being saved, the news of an earlier one does not know it, and the answer comes anyway.
  useEffect(() => {
    if (prefsWaiting.current === 0) setPrefs(boot.prefs);
  }, [boot.prefs]);

  const refreshPerms = () => api.permissions().then(setPerms).catch(() => {});
  useEffect(() => {
    api.summaryBackends().then(setBackends).catch(() => {});
    refreshPerms();
    api.listVoices().then(setVoices).catch(() => {});
    api.settingsOptions().then(setOptions).catch(() => setOptions(NO_OPTIONS));
    // Permissions change in System Settings, so look again whenever the window comes back.
    window.addEventListener("focus", refreshPerms);
    return () => window.removeEventListener("focus", refreshPerms);
  }, []);
  // Task Manager and Windows Settings can turn open at login off and on again.
  useEffect(() => {
    if (!isWindows) return;
    const refresh = () => api.loginState().then(({ on, blocked }) => {
      // A save that runs brings its own answer.
      if (pendingSaves.current) return;
      const login = { open_at_login: on, open_at_login_blocked: blocked ?? undefined };
      confirmed.current = { ...confirmed.current, ...login };
      latest.current = { ...latest.current, ...login };
      setS(latest.current);
    }).catch(() => {});
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, []);

  // Each change applies on top of the latest settings, and saves go one at a time, so a
  // name edit and a model click in quick succession can't undo each other.
  const latest = useRef<Settings>(boot.settings);
  // The settings as the backend last saved them. A refused change goes back to these.
  const confirmed = useRef<Settings>(boot.settings);
  const queue = useRef<Promise<void>>(Promise.resolve());
  const pendingSaves = useRef(0);
  // The error toast each setting last raised, so saving that setting again clears it.
  const refusals = useRef(new Map<string, string>());
  /** Answers with the reason of a refusal, or null when the change is saved. */
  const save = (patch: Partial<Settings>): Promise<string | null> => {
    latest.current = { ...latest.current, ...patch };
    setS(latest.current);
    pendingSaves.current++;
    const result = queue.current.then(async () => {
      let saved: Settings;
      try {
        const payload: Settings = { ...latest.current };
        for (const k of EXTRA_KEYS) if (!(k in patch)) delete payload[k];
        saved = await api.saveSettings(payload);
      } catch (e) {
        pendingSaves.current--;
        // Take the refused change out, or every later save sends it again and fails too.
        // A later change to the same setting stays.
        latest.current = withoutPatch(latest.current, patch, confirmed.current);
        setS(latest.current);
        notify(errorText(e), "error");
        for (const key of Object.keys(patch)) refusals.current.set(key, errorText(e));
        return errorText(e);
      }
      pendingSaves.current--;
      for (const key of Object.keys(patch)) {
        const refusal = refusals.current.get(key);
        if (refusal === undefined) continue;
        dismissToast(refusal);
        refusals.current.delete(key);
      }
      confirmed.current = saved;
      if (pendingSaves.current === 0) {
        latest.current = saved;
        setS(saved);
        onSaved(saved);
      }
      try {
        // A new speech model or speaker model may need files: fetch them now, not at Record.
        if (patch.model || patch.speaker_model) {
          const files = await api.modelsStatus();
          if (files.some((f) => !f.installed)) await api.downloadModels();
        }
      } catch (e) {
        notify(errorText(e), "error");
      }
      return null;
    });
    queue.current = result.then(() => {});
    return result;
  };

  // Recording sounds, the global shortcut and updates live in prefs.json, saved on their own.
  // They go one at a time too. Only the answer to the last change counts, because an earlier
  // one does not know that change, and the switch would go back for a moment.
  const prefsQueue = useRef<Promise<unknown>>(Promise.resolve());
  const prefsChange = useRef(0);
  const changePrefs = async (next: AppPrefs) => {
    const before = prefs;
    const change = ++prefsChange.current;
    prefsWaiting.current++;
    setPrefs(next);
    const result = prefsQueue.current.then(() => api.saveAppPrefs(next));
    prefsQueue.current = result.catch(() => {});
    try {
      const saved = await result;
      if (change === prefsChange.current) setPrefs(saved);
    } catch (e) {
      if (change === prefsChange.current) setPrefs(before);
      notify(`Not saved: ${errorText(e)}`, "error");
    } finally {
      prefsWaiting.current--;
    }
  };

  return { s, save, options, backends, perms, refreshPerms, voices, setVoices, prefs, changePrefs };
}

/** Esc leaves Settings. The Reset dialog takes Esc for itself while it is open. */
function useEscape(onBack: () => void, resetOpen: boolean) {
  const state = useRef({ onBack, resetOpen });
  state.current = { onBack, resetOpen };
  useEffect(() => {
    const esc = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented || state.current.resetOpen) return;
      e.preventDefault();
      state.current.onBack();
    };
    window.addEventListener("keydown", esc);
    return () => window.removeEventListener("keydown", esc);
  }, []);
}
