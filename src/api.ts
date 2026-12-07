import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { SyncService } from "./sync";
import { searchResponse } from "./util";

export type Kind = "call" | "in-person";

export interface Settings {
  output_dir: string;
  model: string;
  summary_engine: "none" | "claude" | "ollama";
  claude_path: string | null;
  ollama_model: string;
  user_name: string;
  // Filled by the backend. Leave a field out of a save to keep its stored value.
  transcription_language?: string;
  summary_language?: string;
  input_device?: string;
  speaker_separation?: boolean;
  silence_stop_minutes?: number;
  keep_audio_days?: number;
  call_detection?: boolean;
  /** Leave Margin out of screen sharing and screenshots. On by default. */
  hide_from_screen_share?: boolean;
  vocabulary?: string[];
  summary_instructions?: string;
  open_at_login?: boolean;
  /** Transcribe during the meeting. On by default, for every model. */
  rolling_transcription?: boolean;
  /** Ollama summaries answer without thinking first. On by default (D69). */
  ollama_fast?: boolean;
  /** Move meeting audio out of the meetings folder to this Mac once it is ready. Off by default (D113). */
  local_audio?: boolean;
  /** Core's speaker model set: Standard or Better (D72). */
  speaker_model?: "legacy" | "community-1";
  /** Core's knowledge wiki after each meeting, facts from the frontmatter only (D70). */
  knowledge_enabled?: boolean;
  knowledge_adapter?: "obsidian" | "wiki" | "para";
  knowledge_path?: string;
  /** A command run after each processed meeting, with the meeting path appended. "" is off. */
  post_record?: string;
  /** Start notes from my calendar. Off by default. Turning it on asks macOS for Calendars access. */
  calendar?: boolean;
}

/** A calendar event that Margin offers to take notes for. `start` reads "YYYY-MM-DD HH:MM". */
export interface CalendarOffer {
  title: string;
  start: string;
  url: string | null;
  attendees: string[];
  /** Minutes from when it arrives until the event is 5 minutes old. The banner closes then. */
  open_minutes: number;
}

export interface SettingsOptions {
  languages: { code: string; name: string }[];
  input_devices: string[];
  silence_stop_minutes: number[];
  keep_audio_days: number[];
}

export interface LiveLine {
  line: number;
  offset_ms: number;
  text: string;
  speaker: "you" | "them" | null;
}

export interface RecorderView {
  recording: boolean;
  stopping: boolean;
  kind: Kind | null;
  title: string | null;
  started_at: string | null;
  elapsed_secs: number;
  level: number;
  lines: LiveLine[];
  notes: string;
  /** How far transcribing during the meeting has come (the `rolling` event has the same). */
  rolling: RollingProgress | null;
  /** A sentence to show as it is while the call audio has a problem now. Null when all is well. */
  capture_alert: string | null;
  /** The alert is about a silent microphone: the live view offers Change microphone. */
  capture_alert_mic?: boolean;
  /** On Hold: nothing is recorded until Resume (D105). */
  held: boolean;
  /** The microphone of a call is muted (D106). */
  muted: boolean;
  /** Screen snapshots taken so far (D107). */
  snaps: number;
}

/** One screen snapshot of a recording (capturelog.rs `Snap`, D107). */
export interface Snap {
  at: string;
  at_secs: number;
  file: string;
  app: string;
  title: string;
  text: string;
}

/** Transcribing during the meeting, as rolling.rs reports it. */
export interface RollingProgress {
  pieces: number;
  failed: number;
  covered_secs: number;
  compute_secs: number;
  redone: number;
  /** Why it stopped early. Null while it works. */
  stopped: string | null;
  /** Seconds of the meeting that are not transcribed yet. */
  behind_secs: number;
  recorded_secs: number;
}

/** Margin's own preferences (prefs.json), not minutes-core's config. */
export interface AppPrefs {
  sound_cues: boolean;
  record_shortcut: boolean;
  auto_update: boolean;
  /** Hide the window and show the recording chip while Margin records (D53). */
  recording_chip: boolean;
  /** "whisper", or the Apple Speech locale of the live transcript (D56). */
  live_transcript: string;
  /** Windows: Whisper runs on the graphics card. Off sends it to the CPU (D63). */
  use_gpu: boolean;
  /** Snap the meeting window when its content changes (D107). */
  screen_auto_capture: boolean;
}

/** The updater's state. `ready` is a newer version that is downloaded. */
export interface UpdateStatus {
  supported: boolean;
  current: string;
  ready: string | null;
  notes: string | null;
  checking: boolean;
  checked_secs_ago: number | null;
  error: string | null;
}

export interface Boot {
  onboarded: boolean;
  settings: Settings;
  prefs: AppPrefs;
  recorder: RecorderView;
  orphaned_draft: string | null;
  upstream_tag: string;
  version: string;
}

export interface MeetingSummary {
  path: string;
  title: string;
  date: string | null;
  duration: string | null;
  kind: string;
  status: string | null;
  snippet: string;
  people: string[];
  /** The file this one is a sync conflict copy of, such as `Plan.md` for `Plan (1).md` (D112). */
  conflict_of?: string | null;
}

export interface Turn {
  speaker: string | null;
  ts: string;
  text: string;
  source: "MICROPHONE" | "SYSTEM" | null;
}

export interface Speaker {
  label: string;
  name: string | null;
  turns: number;
}

export interface MeetingDetail extends MeetingSummary {
  attendees: string[];
  sections: { heading: string; body: string }[];
  notes: string;
  transcript: Turn[];
  speakers: Speaker[];
  in_obsidian_vault: boolean;
  has_audio: boolean;
  action_items: ActionItem[];
  /** Margin is writing this meeting's summary now. */
  summarizing: boolean;
  /** From core's record of the job that wrote this file, or null when there is none (D58). */
  times: JobTimes | null;
  /** One or two sentences, when the call side was not captured in this meeting. Null when there is nothing to say. */
  capture_notice: string | null;
}

/** RFC 3339 times from core's job record. A field is null when the record does not have it. */
export interface JobTimes {
  recording_started_at: string | null;
  recording_finished_at: string | null;
  /** When processing ended. Only for a job that produced a meeting. */
  ready_at: string | null;
}

export interface ActionItem {
  task: string;
  assignee: string | null;
  due: string | null;
  done: boolean;
}

export type JobState =
  | "queued" | "transcribing" | "transcript-only" | "diarizing" | "summarizing"
  | "saving" | "needs-review" | "complete" | "failed";

/** A processing job. The times are flattened in from core's record (D58). */
export interface Job extends JobTimes {
  id: string;
  title: string | null;
  state: JobState;
  stage: string | null;
  output_path: string | null;
  created_at: string;
  error: string | null;
  draft: string | null;
  /** The user dismissed this failed job, so the sidebar no longer lists it. */
  dismissed: boolean;
}

export interface ModelFile {
  id: string;
  label: string;
  url: string;
  approx_bytes: number;
  installed: boolean;
  /** The live transcript model. Recording does not wait for it. */
  live: boolean;
  /** No download exists: the user copies the file into the models folder (D81). */
  local_only: boolean;
}

/** A model with no download (D81): no file, a file Margin can use, or one it cannot. */
export type LocalModelState = "missing" | "ready" | "invalid";

export interface LocalModelStatus {
  id: string;
  state: LocalModelState;
  /** Where Margin keeps the file: `ggml-<id>.bin` in the models folder. */
  dest: string;
}

export interface ModelProgress {
  id: string;
  downloaded: number;
  total: number;
  finished: boolean;
  all_done: boolean;
  error: string | null;
}

export type PermState = "granted" | "denied" | "not-determined" | "unknown";
export interface Permissions {
  microphone: PermState;
  system_audio: PermState;
  /** For screen snapshots only (D107). */
  screen_recording: PermState;
}

export interface Backends {
  claude_path: string | null;
  ollama_running: boolean;
  ollama_models: string[];
}

/** A fact below the wiki's confidence threshold, waiting for Accept, Edit or Reject (D114). */
export interface ReviewFact {
  id: string;
  meeting_path: string;
  person_name: string;
  text: string;
  category: string;
  confidence: string;
  source_date: string;
}

export interface KnowledgeReview {
  facts: ReviewFact[];
  /** Groups of names from the library that may be one person. */
  people: string[][];
}

/** One file of a sync conflict pair (D112). */
export interface ConflictSide {
  path: string;
  name: string;
  text: string;
  modified: string | null;
  bytes: number;
  /** This file's text of each part in `ConflictPair.differs`, in that order. null: the file has no such section. */
  parts: { heading: string; text: string | null }[];
}

export interface ConflictPair {
  original: ConflictSide;
  copy: ConflictSide;
  /** Section headings that differ, and "Frontmatter". Empty when the files are the same. */
  differs: string[];
}

/** The `meetings-changed` event: meeting files that another app changed, added or removed (D111). */
export interface MeetingsChanged {
  changed: string[];
  removed: string[];
}

/** The brain model (D110): from Ollama's downloaded list and its in-memory list. */
export interface BrainView {
  model: string;
  state: "no_ollama" | "not_installed" | "ready" | "loaded";
  keep_alive: string;
}

export interface ResetPreview {
  output_dir: string;
  meeting_count: number;
  models_bytes: number;
  voice_count: number;
  upstream_app_installed: boolean;
}

export interface Voice {
  slug: string;
  name: string;
  samples: number;
}

export interface ChatSource {
  path: string;
  title: string;
}

export interface ChatMessage {
  role: "user" | "assistant";
  text: string;
  sources: ChatSource[];
  error: string | null;
  stopped: boolean;
  at: string;
}

/** One Ask conversation: about one meeting, or across all of them (meeting = null). */
export interface ChatThread {
  key: string;
  meeting: string | null;
  session_id: string | null;
  messages: ChatMessage[];
  running: boolean;
  partial: string;
  activity: string | null;
  elapsed_secs: number;
}

export interface ChatReadiness {
  ready: boolean;
  problem: "not-installed" | "not-signed-in" | "too-old" | null;
  message: string | null;
}

/** Seconds of audio for each source. A call has all three. A meeting in person has `recording`. */
export interface SourceSecs {
  recording: number | null;
  voice: number | null;
  system: number | null;
}
export interface MachineFacts {
  /** "ac", "battery" or "ups". */
  power_source: string | null;
  /** "nominal", "fair", "serious" or "critical". */
  thermal_state: string | null;
}
export interface CheckpointFacts {
  offered: number;
  accepted: number;
  rejected: number;
  covered_secs: number;
  audio_secs: number;
  rejected_by_reason: Record<string, number>;
}
export interface StageFacts {
  state: string;
  stage: string | null;
  started_at: string;
  ended_at: string | null;
  wall_secs: number | null;
  /** Null where Margin does not measure sleep (Windows). */
  asleep_secs: number | null;
}
export interface AttemptFacts {
  number: number;
  started_at: string;
  ended_at: string | null;
  wall_secs: number | null;
  asleep_secs: number | null;
  /** "complete", "needs-review", "failed", or "interrupted". */
  outcome: string | null;
  error_kind: string | null;
  stages: StageFacts[];
  checkpoint: CheckpointFacts;
}
/** Why a job took the time it took (jobfacts.rs). It has no title, name or file name. */
export interface JobFacts {
  version: number;
  job_id: string;
  margin_version: string;
  core_commit: string;
  model: string | null;
  engine: string | null;
  kind: "call" | "in-person" | null;
  recording: {
    started_at: string | null;
    stopped_at: string | null;
    audio_secs: SourceSecs;
    at_start: MachineFacts;
    at_stop: MachineFacts;
  };
  rolling: {
    on: boolean;
    pieces: number;
    failed: number;
    redone: number;
    compute_secs: number;
    behind_secs: number;
    recorded_secs: number;
    stopped: string | null;
    covered_secs: SourceSecs;
  };
  attempts: AttemptFacts[];
  /** The audio that rolling transcription had not covered at Stop, for each source. */
  audio_left_at_stop: SourceSecs;
  /** Seconds that the Mac slept during the job. Null where it is not measured. */
  asleep_secs: number | null;
}

export interface SearchHit {
  path: string;
  excerpt: string;
  /** Search by meaning found this meeting (D116). Hits then come in rank-fusion order, not by date. */
  by_meaning?: boolean;
}

/** Search by meaning (D115). `indexing` is [checked, total] while the index catches up. */
export interface MeaningView {
  on: boolean;
  helper: boolean;
  model: boolean;
  indexing: [number, number] | null;
}

/** What `search_meetings` answers (D93). `corrected` is the spelling that it searched for
 * instead of the query, such as "warranty" for "warrnty". It is null when the query was used
 * as typed. */
export interface SearchResponse {
  hits: SearchHit[];
  corrected?: string | null;
}

export const api = {
  boot: () => invoke<Boot>("boot"),
  saveSettings: (settings: Settings) => invoke<Settings>("save_settings", { settings }),
  settingsOptions: () => invoke<SettingsOptions>("settings_options"),
  saveAppPrefs: (prefs: AppPrefs) => invoke<AppPrefs>("save_app_prefs", { prefs }),
  updateStatus: () => invoke<UpdateStatus>("update_status"),
  checkUpdates: () => invoke<UpdateStatus>("check_updates"),
  installUpdate: () => invoke<void>("install_update"),
  folderChoices: () =>
    invoke<{ default_dir: string; obsidian_vaults: { name: string; path: string }[] }>("folder_choices"),
  /** The service that syncs the folder: OneDrive on Windows, iCloud on macOS. Null if none. */
  folderSyncService: (path: string) => invoke<SyncService | null>("folder_sync_service", { path }),
  completeOnboarding: () => invoke<void>("complete_onboarding"),
  modelsStatus: () => invoke<ModelFile[]>("models_status"),
  downloadModels: () => invoke<void>("download_models"),
  localModelStatus: (id: string) => invoke<LocalModelStatus>("local_model_status", { id }),
  /** Checks the chosen file and copies it into the models folder (D104). */
  addLocalModel: (id: string, path: string) => invoke<LocalModelStatus>("add_local_model", { id, path }),
  permissions: () => invoke<Permissions>("permissions_state"),
  requestPermission: (which: "microphone" | "system-audio" | "screen-recording") => invoke<PermState>("request_permission", { which }),
  openPrivacySettings: (pane: "microphone" | "system-audio" | "screen-recording") => invoke<void>("open_privacy_settings", { pane }),
  summaryBackends: () => invoke<Backends>("summary_backends"),
  brainState: (model: string) => invoke<BrainView>("brain_state", { model }),
  pullBrainModel: (model: string) => invoke<BrainView>("pull_brain_model", { model }),
  startRecording: (kind: Kind, title?: string) => invoke<RecorderView>("start_recording", { kind, title: title ?? null }),
  /** Record a call under the event's title. The backend opens its call link only when it is https. */
  deskCommand: () => invoke<string | null>("desk_command"),
  startCalendarNotes: (offer: CalendarOffer) => invoke<RecorderView>("start_calendar_notes", { offer }),
  stopRecording: (notes: string | null, title: string | null) =>
    invoke<{ job_id: string; title: string | null }>("stop_recording", { notes, title }),
  recorderView: () => invoke<RecorderView>("recorder_view"),
  /** Hold (true) or Resume (false) the recording, in the same meeting file (D105). */
  holdRecording: (held: boolean) => invoke<RecorderView>("hold_recording", { held }),
  /** Mute the microphone of a call: its stem gets digital silence (D106). */
  setMicMuted: (muted: boolean) => invoke<RecorderView>("set_mic_muted", { muted }),
  /** Snap the frontmost window that is not Margin's. The first snap asks for Screen Recording (D107). */
  snapScreen: () => invoke<Snap>("snap_screen"),
  /** Hide the window during a recording, so only the recording chip shows. */
  shrinkToChip: () => invoke<void>("shrink_to_chip"),
  /** Enter or leave the notepad view: the window goes narrow, or back to its last wide frame (D57). */
  toggleNotepad: () => invoke<void>("toggle_notepad"),
  setDraftNotes: (text: string) => invoke<void>("set_draft_notes", { text }),
  setRecordingTitle: (title: string) => invoke<void>("set_recording_title", { title }),
  discardOrphanedDraft: () => invoke<void>("discard_orphaned_draft"),
  listJobs: () => invoke<Job[]>("list_jobs"),
  /** The live transcript lines kept with a job, shown as a draft until the meeting opens. */
  liveDraft: (jobId: string) => invoke<LiveLine[]>("live_draft", { jobId }),
  retryJob: (id: string) => invoke<void>("retry_job", { id }),
  dismissJob: (id: string) => invoke<void>("dismiss_job", { id }),
  listMeetings: () => invoke<MeetingSummary[]>("list_meetings"),
  readMeeting: (path: string) => invoke<MeetingDetail>("read_meeting", { path }),
  saveNotes: (path: string, notes: string) => invoke<void>("save_notes", { path, notes }),
  setMeetingTitle: (path: string, title: string) => invoke<void>("set_meeting_title", { path, title }),
  search: (query: string) => invoke<SearchHit[] | SearchResponse>("search_meetings", { query }).then(searchResponse),
  trashMeeting: (path: string) => invoke<void>("trash_meeting", { path }),
  conflictPair: (path: string) => invoke<ConflictPair>("conflict_pair", { path }),
  keepConflict: (path: string, keepCopy: boolean) => invoke<string>("keep_conflict", { path, keepCopy }),
  knowledgeReview: () => invoke<KnowledgeReview>("knowledge_review"),
  knowledgeDecide: (id: string, accept: boolean, text: string | null) => invoke<KnowledgeReview>("knowledge_decide", { id, accept, text }),
  knowledgeMerge: (from: string, into: string) => invoke<KnowledgeReview>("knowledge_merge", { from, into }),
  meaningState: () => invoke<MeaningView>("meaning_state"),
  setMeaningSearch: (on: boolean) => invoke<MeaningView>("set_meaning_search", { on }),
  /** Downloads the meaning model. Call it only from the Download button (D115). */
  downloadMeaningModel: () => invoke<MeaningView>("download_meaning_model"),
  reveal: (path: string) => invoke<void>("reveal_in_finder", { path }),
  openInObsidian: (path: string) => invoke<void>("open_in_obsidian", { path }),
  renameSpeaker: (path: string, label: string, name: string, rememberVoice: boolean) =>
    invoke<{ voice_saved: boolean; note: string | null }>("rename_speaker", { path, label, name, rememberVoice }),
  summarize: (path: string) => invoke<void>("summarize_meeting", { path }),
  /** `task` is the item's text as shown. The backend refuses the tick when the item at
   * `index` has another text now, for example after a new summary. */
  setActionItem: (path: string, index: number, done: boolean, task: string) =>
    invoke<void>("set_action_item", { path, index, done, task }),
  /** The recording's file path, readable through the asset protocol (convertFileSrc). */
  meetingAudio: (path: string) => invoke<string>("meeting_audio", { path }),
  listVoices: () => invoke<Voice[]>("list_voices"),
  forgetVoice: (slug: string) => invoke<void>("forget_voice", { slug }),
  resetPreview: () => invoke<ResetPreview>("reset_preview"),
  reset: (options: { delete_meetings: boolean; delete_models: boolean; forget_voices: boolean }) =>
    invoke<{ meetings_trashed: number; models_deleted: boolean; voices_forgotten: number }>("reset_app", { options }),
  mcpSnippet: () => invoke<string>("mcp_snippet"),
  chatStatus: () => invoke<ChatReadiness>("chat_status"),
  chatThread: (meeting: string | null) => invoke<ChatThread>("chat_thread", { meeting }),
  chatSend: (meeting: string | null, text: string) => invoke<ChatThread>("chat_send", { meeting, text }),
  chatStop: (meeting: string | null) => invoke<void>("chat_stop", { meeting }),
  chatClear: (meeting: string | null) => invoke<void>("chat_clear", { meeting }),
  /** The facts of a job, or null when it has none (an older job). */
  jobFacts: (jobId: string) => invoke<JobFacts | null>("job_facts", { jobId }),
  /** The facts of the newest job that wrote this meeting file. */
  meetingFacts: (path: string) => invoke<JobFacts | null>("meeting_facts", { path }),
  /** Plain text for "Copy diagnostics": no title, no names, no file names. */
  diagnosticsText: (jobId: string) => invoke<string | null>("diagnostics_text", { jobId }),
};

/** The recording chip's window (src/chip, src-tauri/src/chip.rs). */
export const chipApi = {
  /** Does the chip show now? Asked once the page listens for changes. */
  hello: () => invoke<boolean>("chip_hello"),
  /** Fit the window to the pill, in points. The window stays on the right edge. */
  width: (width: number) => invoke<void>("chip_width", { width }),
  dragStart: () => invoke<void>("chip_drag_start"),
  /** Points the pointer moved down since the drag started. */
  drag: (dy: number) => invoke<void>("chip_drag", { dy }),
  dragEnd: () => invoke<void>("chip_drag_end"),
  nudge: (dy: number) => invoke<void>("chip_nudge", { dy }),
  releaseFocus: () => invoke<void>("chip_release_focus"),
  stop: () => invoke<void>("chip_stop"),
  openNotes: () => invoke<void>("chip_open_notes"),
};

export function on<T>(event: string, handler: (payload: T) => void): Promise<UnlistenFn> {
  return listen<T>(event, (e) => handler(e.payload));
}

export function errorText(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  return JSON.stringify(e);
}
