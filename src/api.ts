import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { AddOutcome, FirstCopy } from "./added";
import type { SearchAt } from "./find";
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
  /** Windows turned it off, and only Windows can turn it on. */
  open_at_login_blocked?: "user" | "policy";
  /** Transcribe during the meeting. On by default, for every model. */
  rolling_transcription?: boolean;
  /** Ollama summaries answer without thinking first. On by default (D69). */
  ollama_fast?: boolean;
  /** Move meeting audio out of the meetings folder to this Mac once it is ready. Off by default (D213). */
  local_audio?: boolean;
  /** Core's speaker model set: Standard or Better (D72). */
  speaker_model?: "legacy" | "community-1";
  /** Core's knowledge wiki after each meeting, facts from the frontmatter only (D70). */
  knowledge_enabled?: boolean;
  knowledge_adapter?: "obsidian" | "wiki" | "para";
  knowledge_path?: string;
  /** A command run after each processed meeting, with the meeting path appended. "" is off. */
  post_record?: string;
}

/** A meeting that Margin offers to record. `start` reads "YYYY-MM-DD HH:MM". */
export interface CalendarOffer {
  id: string;
  title: string;
  start: string;
  /** Seconds since 1970. The offer ends with its meeting. */
  end: number;
  /** The folder that the meeting goes to. Only the events of the home page have it. */
  folder?: string | null;
}

/** A meeting that a recording can be of (calendar/suggest.rs). */
export interface MeetingChoice {
  id: string;
  title: string;
  /** "YYYY-MM-DD HH:MM", local. */
  start: string;
  /** Where a yes puts the meeting. Null is Not sorted. */
  folder: { id: string; name: string } | null;
}

/** The question after a start by hand: "Is this Weekly review?". */
export interface Question {
  meetings: MeetingChoice[];
}

/** A place with calendars (calendar/sources.rs). It never has the link or a key. */
export interface CalendarSource {
  id: string;
  kind: "system" | "link" | "google";
  provider: string;
  label: string;
  on: boolean;
  /** Seconds since 1970. */
  updated: number | null;
  /** One plain sentence. */
  problem: string | null;
  /** The user must do something. Else Margin tries again itself. */
  ended: boolean;
  fix: "allow" | "paste" | "sign-in" | null;
  /** `folder` is "invites", "none" or "folder:<id>". */
  calendars: { id: string; name: string; on: boolean; folder: string }[];
}

export interface CalendarState {
  on: boolean;
  /** This computer has calendars of its own that Margin can read. */
  has_system: boolean;
  /** This build can sign in to Google. */
  google: boolean;
  /** Google shows its warning page, because it has not checked the app. */
  google_warns: boolean;
  sources: CalendarSource[];
}

export interface SettingsOptions {
  languages: { code: string; name: string }[];
  input_devices: string[];
  silence_stop_minutes: number[];
  keep_audio_days: number[];
  local_audio_dir: string;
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
  /** Stop waits for the piece that rolling transcription is on. */
  finishing: boolean;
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
  /** On Hold: nothing is recorded until Resume (D205). */
  held: boolean;
  /** The microphone of a call is muted (D206). */
  muted: boolean;
  /** Screen snapshots taken so far (D207). */
  snaps: number;
  /** From when a side that was not recorded works again (D117). Shown for a minute. */
  capture_note: string | null;
  /** The levels of the two sides of a call. Null in person. */
  sides: Sides | null;
  /** No audio comes in, or every side is lost, so the level meter shows nothing. */
  capture_dead: boolean;
  /** Null when there is nothing to ask, or the user answered. */
  question: Question | null;
}

export interface Sides {
  you: number;
  them: number;
  you_lost: boolean;
  them_lost: boolean;
}

/** A part of a finished meeting that was not recorded. `sound` is a recording with one track. */
export interface MissingPart {
  side: "you" | "them" | "sound";
  from_secs: number;
  to_secs: number;
  /** Another output was recorded in this time, so nobody knows if the call is there. */
  maybe?: boolean;
}

/** The `recorder-tick` event, twice a second while a recording runs. */
export interface Tick {
  elapsed_secs: number;
  level: number;
  sides: Sides | null;
  capture_dead: boolean;
}

/** One screen snapshot of a recording (capturelog.rs `Snap`, D207). */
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
  /** A piece waits while the last meeting is transcribed. */
  waiting?: boolean;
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
  /** Snap the window of a call when its content changes. Off by default (D222). */
  screen_auto_capture: boolean;
  /** The text size of the main window in percent (D126). */
  text_size?: number;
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
  upstream_tag: string;
  version: string;
}

/** What the start page says at its top until the person did something about it (D134). */
export interface HomeNotes {
  /** The meetings folder that is not there. */
  folder_gone: string | null;
  /** The meetings folder that Margin made again for a recording. */
  folder_made: string | null;
  /** Audio with no meeting. `dismiss` is false while it is where the recorder writes. */
  audio: { path: string; dismiss: boolean }[];
  /** The folders whose Claude account must be chosen again. */
  accounts: { id: string; name: string }[];
  /** The notes of a recording that a crash ended. */
  draft: string | null;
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
  /** The file this one is a sync conflict copy of, such as `Plan.md` for `Plan (1).md` (D212). */
  conflict_of?: string | null;
  /** The folder's id, "hidden", or "" for Not sorted (D107). */
  folder: string;
}

/** The Claude account of a folder, as the CLI named it when the user chose it. */
export interface ClaudeChoice {
  /** The CLI's config folder. Null is its default sign-in. */
  config_dir: string | null;
  email: string;
  org_name: string | null;
}

export interface Folder {
  id: string;
  name: string;
  color: string;
  /** "@example.com" or "maya@example.com": who is invited. */
  rules: string[];
  /** Null is "No Claude". */
  claude: ClaudeChoice | null;
  /** Its meetings show on the home page of All meetings (D140). */
  on_home: boolean;
}

export interface FoldersState {
  /** The wall is on: only a folder's own account can read its meetings. */
  started: boolean;
  folders: Folder[];
}

export interface MovedMeeting {
  path: string;
  from_path: string;
  from: string;
}

export interface MoveReport {
  moved: MovedMeeting[];
  failed: { path: string; error: string }[];
  /** Meetings that are still processed. They move when they are ready. */
  waiting: number;
}

export interface ClaudeAccount {
  config_dir: string | null;
  email: string | null;
  org_name: string | null;
  state: "ok" | "signed-out" | "unclear";
  message: string | null;
  /** The command that signs in to this account. */
  sign_in: string;
}

export interface ClaudeAccounts {
  installed: boolean;
  accounts: ClaudeAccount[];
  /** The command that adds one more account. */
  add: string;
}

export interface Turn {
  speaker: string | null;
  ts: string;
  text: string;
  source: "MICROPHONE" | "SYSTEM" | null;
}

/** One person of the transcript. A person can have more than one label in the file (people.rs). */
export interface Speaker {
  /** The label that stands for the person: the first of `labels`. */
  label: string;
  /** Every label in the file that is this person. */
  labels: string[];
  name: string | null;
  /** What the app shows: the name, "You", "Them", "Speaker 2" or "Unknown speaker". */
  display: string;
  /** Lines that Margin cannot give to one person. They are not one more person. */
  unsure: boolean;
  /** The microphone's own person, the user. */
  you: boolean;
  /** The place of the voice among the voices of the file, for its colour. Null for you and for unsure lines. */
  place: number | null;
  turns: number;
}

/** The content of the meeting file that the notes were typed on. */
export interface LoadedNotes {
  notes: string;
  revision: string;
}

/** `hold` keeps the notes only in a draft. `merge` keeps the notes of another app too.
 * `replace` is *Keep mine*. */
export type SaveHow = "save" | "hold" | "merge" | "replace";

/** `reload`: saved, and the file has a change of another app. `ask`: not saved, because
 * another app changed the notes. */
export type SaveResult = "saved" | "reload" | "ask";

export interface MeetingDetail extends MeetingSummary {
  revision: string;
  attendees: string[];
  sections: { heading: string; body: string }[];
  /** The snapshots of the screen, from Margin's own folder. They are not in the meeting file (D222). */
  screens: { folder: string; text: string } | null;
  notes: string;
  /** Set when `notes` is a draft that waits for the answer to "Changed on disk. Reload?". */
  typed_on: LoadedNotes | null;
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
  /** The file name of a recording that the user added. Null for one that Margin made. */
  added_from: string | null;
  /** The Note that this meeting was made from, while it is there. */
  made_from: FirstCopy | null;
  /** The meeting that was made from this Note. Its `path` is null until it has a file. */
  made_into: FirstCopy | null;
  /** The parts that were not recorded, from the audio of the meeting (D117). */
  missing: MissingPart[];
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
  /** Set for a recording that the user added (D108). */
  added: { name: string; note: boolean } | null;
  /** The folder that the meeting goes to, when Margin knows it before the job ends. */
  folder?: string | null;
}

/** Settings → Phone recordings (inbox.rs). */
export interface PhoneInbox {
  on: boolean;
  folder: string | null;
  /** "iCloud Drive", "Google Drive", "OneDrive" or "Dropbox", when the place of the folder says so. */
  cloud: string | null;
  waiting: number;
  problems: { name: string; reason: string }[];
  paused: string | null;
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
  /** For screen snapshots only (D207). */
  screen_recording: PermState;
}

export interface Backends {
  claude_path: string | null;
  ollama_running: boolean;
  ollama_models: string[];
}

/** A fact below the wiki's confidence threshold, waiting for Accept, Edit or Reject (D214). */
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
  /** Folders are in use, so the wiki is off and the two lists are empty (D214). */
  folders: boolean;
}

/** One file of a sync conflict pair (D212). */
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

/** The `meetings-changed` event: meeting files that another app changed, added or removed (D211). */
export interface MeetingsChanged {
  changed: string[];
  removed: string[];
}

/** The brain model (D210): from Ollama's downloaded list and its in-memory list. */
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
  folder_count: number;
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
  /** Claude does not see the messages before this one: they went to another folder. */
  fresh_from: number;
  running: boolean;
  partial: string;
  activity: string | null;
  elapsed_secs: number;
}

export interface ChatReadiness {
  ready: boolean;
  problem: "not-installed" | "not-signed-in" | "too-old" | "no-claude" | "account" | null;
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
  /** Search by meaning found this meeting (D216). Hits then come in rank-fusion order, not by date. */
  by_meaning?: boolean;
  /** The line of the excerpt, to open the meeting at it (D121). */
  at?: SearchAt;
}

/** The days that the search took from the query (D120). */
export interface SearchDates {
  /** The first and the last day, as "2026-12-15". */
  from: string;
  to: string;
  /** The word that was searched too, "may" or "march". */
  word?: string;
  /** No meeting of these days matched, so the hits are for the words as typed. */
  none: boolean;
}

/** Search by meaning (D215). `indexing` is [checked, total] while the index catches up. */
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
  dates?: SearchDates;
}

export type ClaudeProgram = "code" | "desktop";

export interface ClaudeLink {
  id: string;
  /** The account of the folder at the click. */
  account: string;
  last_read: string | null;
  /** Why the program gets nothing, although Margin has the record. */
  problem: string | null;
}

export interface ConnectState {
  code: { installed: boolean; link: ClaudeLink | null };
  desktop: { installed: boolean; link: ClaudeLink | null };
  /** The Microsoft Store package: a Claude program cannot start it. */
  store_build: boolean;
}

export interface ConnectPlan {
  steps: string[];
  /** What Margin cannot check. */
  warning: string | null;
}

export interface OldEntry {
  key: string;
  label: string;
}

export const api = {
  boot: () => invoke<Boot>("boot"),
  saveSettings: (settings: Settings) => invoke<Settings>("save_settings", { settings }),
  settingsOptions: () => invoke<SettingsOptions>("settings_options"),
  loginState: () => invoke<{ on: boolean; blocked: "user" | "policy" | null }>("login_state"),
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
  /** Checks the chosen file and copies it into the models folder (D204). */
  addLocalModel: (id: string, path: string) => invoke<LocalModelStatus>("add_local_model", { id, path }),
  permissions: () => invoke<Permissions>("permissions_state"),
  requestPermission: (which: "microphone" | "system-audio" | "screen-recording") => invoke<PermState>("request_permission", { which }),
  openPrivacySettings: (pane: "microphone" | "system-audio" | "screen-recording") => invoke<void>("open_privacy_settings", { pane }),
  summaryBackends: () => invoke<Backends>("summary_backends"),
  brainState: (model: string) => invoke<BrainView>("brain_state", { model }),
  pullBrainModel: (model: string) => invoke<BrainView>("pull_brain_model", { model }),
  /** "Names and words to spell right", as Settings has them. */
  vocabulary: () => invoke<string[]>("vocabulary"),
  /** The answer is the list as Margin keeps it. */
  saveVocabulary: (words: string[]) => invoke<string[]>("save_vocabulary", { words }),
  startRecording: (kind: Kind, title?: string) => invoke<RecorderView>("start_recording", { kind, title: title ?? null }),
  calendarState: () => invoke<CalendarState>("calendar_state"),
  /** Asks every provider now, and answers with what is known so far. */
  refreshCalendars: () => invoke<CalendarState>("refresh_calendars"),
  setCalendarOn: (on: boolean) => invoke<CalendarState>("set_calendar_on", { on }),
  /** Turning it on asks macOS for Calendars access. */
  setSystemCalendars: (on: boolean) => invoke<CalendarState>("set_system_calendars", { on }),
  addCalendarLink: (link: string, name: string) => invoke<CalendarState>("add_calendar_link", { link, name }),
  replaceCalendarLink: (id: string, link: string) => invoke<CalendarState>("replace_calendar_link", { id, link }),
  removeCalendarSource: (id: string) => invoke<CalendarState>("remove_calendar_source", { id }),
  /** Google's page of the apps that can read the account. */
  openGoogleConnections: () => invoke<void>("open_google_connections"),
  /** The recording is of this meeting. The answer is the title that the recording has now. */
  pickLiveMeeting: (id: string) => invoke<string | null>("pick_live_meeting", { id }),
  dismissLiveQuestion: () => invoke<void>("dismiss_live_question"),
  meetingQuestion: (path: string) => invoke<Question | null>("meeting_question", { path }),
  /** `folder` is the id that the question showed. */
  answerQuestion: (path: string, id: string, folder: string | null) => invoke<void>("answer_question", { path, id, folder }),
  dismissQuestion: (path: string) => invoke<void>("dismiss_question", { path }),
  setCalendar: (source: string, calendar: string, on: boolean, folder: string) => invoke<CalendarState>("set_calendar", { source, calendar, on, folder }),
  /** Opens the browser and waits for the user, for 5 minutes at most. */
  googleSignIn: (again: string | null) => invoke<CalendarState>("google_sign_in", { again }),
  cancelSignIn: () => invoke<void>("cancel_sign_in"),
  /** Record a call under the event's title. The backend opens its call link only when it is https. */
  deskCommand: () => invoke<string | null>("desk_command"),
  startCalendarNotes: (offer: CalendarOffer) => invoke<RecorderView>("start_calendar_notes", { offer }),
  stopRecording: (notes: string | null, title: string | null) =>
    invoke<{ job_id: string; title: string | null }>("stop_recording", { notes, title }),
  recorderView: () => invoke<RecorderView>("recorder_view"),
  /** Hold (true) or Resume (false) the recording, in the same meeting file (D205). */
  holdRecording: (held: boolean) => invoke<RecorderView>("hold_recording", { held }),
  /** Mute the microphone of a call: its stem gets digital silence (D206). */
  setMicMuted: (muted: boolean) => invoke<RecorderView>("set_mic_muted", { muted }),
  /** Snap the frontmost window that is not Margin's. The first snap asks for Screen Recording (D207). */
  snapScreen: () => invoke<Snap>("snap_screen"),
  /** Hide the window during a recording, so only the recording chip shows. */
  shrinkToChip: () => invoke<void>("shrink_to_chip"),
  /** Enter or leave the notepad view: the window goes narrow, or back to its last wide frame (D57). */
  toggleNotepad: () => invoke<void>("toggle_notepad"),
  setDraftNotes: (text: string) => invoke<void>("set_draft_notes", { text }),
  setRecordingTitle: (title: string) => invoke<void>("set_recording_title", { title }),
  discardOrphanedDraft: () => invoke<void>("discard_orphaned_draft"),
  homeNotes: () => invoke<HomeNotes>("home_notes"),
  /** `path` is an audio file, or null for the message about the folder. */
  dismissHomeNote: (path: string | null) => invoke<void>("dismiss_home_note", { path }),
  keptAudioToMeeting: (path: string) => invoke<FirstCopy>("kept_audio_to_meeting", { path }),
  listJobs: () => invoke<Job[]>("list_jobs"),
  /** The live transcript lines kept with a job, shown as a draft until the meeting opens. */
  liveDraft: (jobId: string) => invoke<LiveLine[]>("live_draft", { jobId }),
  retryJob: (id: string) => invoke<void>("retry_job", { id }),
  dismissJob: (id: string) => invoke<void>("dismiss_job", { id }),
  /** Copy audio files into Margin and queue them. The originals are only read. */
  addRecordings: (paths: string[]) => invoke<AddOutcome[]>("add_recordings", { paths }),
  /** Transcribe a Note again as a meeting with speakers. Answers with the job id. */
  noteToMeeting: (path: string) => invoke<FirstCopy>("note_to_meeting", { path }),
  phoneInbox: () => invoke<PhoneInbox>("phone_inbox"),
  /** `question` is the number of recordings from before, when the user must answer first. */
  phoneInboxOn: (folder: string, addExisting: boolean | null) =>
    invoke<{ question: number | null; status: PhoneInbox }>("phone_inbox_on", { folder, addExisting }),
  phoneInboxOff: () => invoke<PhoneInbox>("phone_inbox_off"),
  listMeetings: () => invoke<MeetingSummary[]>("list_meetings"),
  readMeeting: (path: string) => invoke<MeetingDetail>("read_meeting", { path }),
  saveNotes: (path: string, notes: string, how: SaveHow, loaded: LoadedNotes) => invoke<SaveResult>("save_notes", { path, notes, how, loaded }),
  dropTypedNotes: (path: string) => invoke<void>("drop_typed_notes", { path }),
  setMeetingTitle: (path: string, title: string) => invoke<void>("set_meeting_title", { path, title }),
  /** `place` is a folder's id, "" for Not sorted, "hidden", or "all" for every meeting that
   * is not hidden. */
  search: (query: string, place: string) => invoke<SearchHit[] | SearchResponse>("search_meetings", { query, place }).then(searchResponse),
  /** The meetings of today that are still to come, when the calendars are on. */
  todayEvents: () => invoke<CalendarOffer[]>("today_events"),
  trashMeeting: (path: string) => invoke<void>("trash_meeting", { path }),
  removedLines: (path: string) => invoke<string[]>("removed_lines", { path }),
  putLinesBack: (path: string, lines: string[]) => invoke<void>("put_lines_back", { path, lines }),
  conflictPair: (path: string) => invoke<ConflictPair>("conflict_pair", { path }),
  keepConflict: (path: string, keepCopy: boolean) => invoke<string>("keep_conflict", { path, keepCopy }),
  knowledgeReview: () => invoke<KnowledgeReview>("knowledge_review"),
  knowledgeDecide: (id: string, accept: boolean, text: string | null) => invoke<KnowledgeReview>("knowledge_decide", { id, accept, text }),
  knowledgeMerge: (from: string, into: string) => invoke<KnowledgeReview>("knowledge_merge", { from, into }),
  meaningState: () => invoke<MeaningView>("meaning_state"),
  setMeaningSearch: (on: boolean) => invoke<MeaningView>("set_meaning_search", { on }),
  /** Downloads the meaning model. Call it only from the Download button (D215). */
  downloadMeaningModel: () => invoke<MeaningView>("download_meaning_model"),
  reveal: (path: string) => invoke<void>("reveal_in_finder", { path }),
  openThirdPartyNotices: () => invoke<void>("open_third_party_notices"),
  openInObsidian: (path: string) => invoke<void>("open_in_obsidian", { path }),
  renameSpeaker: (path: string, labels: string[], name: string, rememberVoice: boolean) =>
    invoke<{ voice_saved: boolean; note: string | null }>("rename_speaker", { path, labels, name, rememberVoice }),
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
    invoke<{ meetings_trashed: number; models_deleted: boolean; voices_forgotten: number; calendars_left: string | null }>("reset_app", { options }),
  // Ask is about a meeting, or a folder, or (without folders) all meetings.
  chatStatus: (meeting: string | null, folder: string | null) => invoke<ChatReadiness>("chat_status", { meeting, folder }),
  chatThread: (meeting: string | null, folder: string | null) => invoke<ChatThread>("chat_thread", { meeting, folder }),
  chatSend: (meeting: string | null, folder: string | null, text: string) => invoke<ChatThread>("chat_send", { meeting, folder, text }),
  chatStop: (meeting: string | null, folder: string | null) => invoke<void>("chat_stop", { meeting, folder }),
  chatClear: (meeting: string | null, folder: string | null) => invoke<void>("chat_clear", { meeting, folder }),
  foldersState: () => invoke<FoldersState>("folders_state"),
  createFolder: (name: string, color: string) => invoke<Folder>("create_folder", { name, color }),
  renameFolder: (id: string, name: string) => invoke<void>("rename_folder", { id, name }),
  setFolderOnHome: (id: string, on: boolean) => invoke<void>("set_folder_on_home", { id, on }),
  setFolderColor: (id: string, color: string) => invoke<void>("set_folder_color", { id, color }),
  setFolderRules: (id: string, rules: string[]) => invoke<void>("set_folder_rules", { id, rules }),
  /** Null is "No Claude". `config_dir` null is the default sign-in of the CLI. */
  setFolderClaude: (id: string, account: { config_dir: string | null } | null) => invoke<void>("set_folder_claude", { id, account }),
  deleteFolder: (id: string) => invoke<MoveReport>("delete_folder", { id }),
  /** `to`: a folder's id, "hidden", "" for Not sorted, or "back" for Unhide. */
  moveMeetings: (paths: string[], to: string) => invoke<MoveReport>("move_meetings", { paths, to }),
  undoMoves: (moved: MovedMeeting[]) => invoke<MoveReport>("undo_moves", { moved }),
  /** How many meetings in Not sorted the rules of this folder would take. */
  folderMatches: (id: string) => invoke<number>("folder_matches", { id }),
  sortIntoFolder: (id: string) => invoke<MoveReport>("sort_into_folder", { id }),
  connectState: (id: string) => invoke<ConnectState>("connect_state", { id }),
  /** What a click on Connect will do. */
  connectPlan: (id: string, program: ClaudeProgram) => invoke<ConnectPlan>("connect_plan", { id, program }),
  connectClaude: (id: string, program: ClaudeProgram) => invoke<void>("connect_claude", { id, program }),
  /** The answer is a note when the entry stays behind, where it does nothing. */
  disconnectClaude: (connection: string) => invoke<string | null>("disconnect_claude", { connection }),
  oldClaudeEntries: () => invoke<OldEntry[]>("old_claude_entries"),
  removeOldClaudeEntry: (key: string) => invoke<void>("remove_old_claude_entry", { key }),
  claudeAccounts: () => invoke<ClaudeAccounts>("claude_accounts"),
  addClaudeDir: (path: string) => invoke<void>("add_claude_dir", { path }),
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
