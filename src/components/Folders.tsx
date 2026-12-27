import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { ask } from "@tauri-apps/plugin-dialog";
import { api, errorText, on, type FoldersState, type MeetingSummary, type MovedMeeting, type MoveReport } from "../api";
import { ALL, colorVar, FIRST_FOLDER_TEXT, HIDDEN, moveText, NOT_SORTED, placeName, progressText, stillTrue, type MoveProgress, type Place } from "../folders";
import { FolderDialog } from "./FolderDialog";
import { MoveMenu } from "./MoveMenu";

interface Folders extends FoldersState {
  /** The folders were read once. Until then nobody knows which ones stay off the home page. */
  read: boolean;
  /** The place that the sidebar shows. */
  place: Place;
  setPlace: (p: Place) => void;
  /** Move meetings to a folder's id, HIDDEN, NOT_SORTED or "back". Shows a message with Undo. */
  move: (paths: string[], to: string) => Promise<void>;
  /** The menu with the places, at a point of the window. */
  openMenu: (paths: string[], from: string, at: { x: number; y: number }) => void;
  /** Make a folder, and put these meetings in it. */
  newFolder: (paths?: string[]) => void;
  editFolder: (id: string) => void;
  reload: () => Promise<void>;
}

const NONE: Folders = {
  started: false, folders: [], read: false, place: ALL, setPlace: () => {}, move: async () => {}, openMenu: () => {}, newFolder: () => {}, editFolder: () => {}, reload: async () => {},
};
const Context = createContext<Folders>(NONE);
export const useFolders = () => useContext(Context);

type Dialog = { kind: "new"; paths: string[] } | { kind: "edit"; id: string };
type Menu = { paths: string[]; from: string; at: { x: number; y: number } };

/** Holds the folders for the whole window, with the parts that any view can open: the
 * dialog of a folder, the move menu, and the message with Undo (D107). */
export function FoldersProvider({ root, meetings, refresh, notify, children }: {
  /** The meetings folder. Another one has other accounts for the folders in it. */
  root: string;
  meetings: MeetingSummary[];
  /** Read the list of meetings again. */
  refresh: () => Promise<void> | void;
  notify: (t: string, tone?: "info" | "error") => void;
  children: ReactNode;
}) {
  const [state, setState] = useState<FoldersState & { read: boolean }>({ started: false, folders: [], read: false });
  const [place, setPlace] = useState<Place>(ALL);
  const [dialog, setDialog] = useState<Dialog | null>(null);
  const [menu, setMenu] = useState<Menu | null>(null);
  const [undo, setUndo] = useState<{ text: string; moved: MovedMeeting[]; bad: boolean } | null>(null);
  // A move that takes longer than a second says how far it is.
  const [progress, setProgress] = useState<MoveProgress | null>(null);
  useEffect(() => {
    const sub = on<MoveProgress | null>("move-progress", setProgress);
    return () => { sub.then((off) => off()); };
  }, []);
  const folders = useRef(state.folders);
  folders.current = state.folders;
  const list = useRef(meetings);
  list.current = meetings;
  const started = useRef(state.started);
  started.current = state.started;

  const reload = useCallback(async () => {
    const next = await api.foldersState().catch(() => null);
    setState((was) => ({ ...(next ?? was), read: true }));
    if (next) {
      setPlace((p) => (p === ALL || p === HIDDEN || p === NOT_SORTED || next.folders.some((f) => f.id === p) ? p : ALL));
    }
    await refresh();
  }, [refresh]);
  useEffect(() => { reload(); }, [reload, root]);

  useEffect(() => {
    if (!undo) return;
    const t = window.setTimeout(() => setUndo(null), 9000);
    return () => window.clearTimeout(t);
  }, [undo]);

  // The meeting can move again with no message: the rules, a folder with a new name, or
  // another window.
  useEffect(() => {
    const sub = on<{ from: string; to: string }>("meeting-moved", ({ from, to }) => setUndo((u) => (u && !stillTrue(u.moved, from, to) ? null : u)));
    return () => { sub.then((off) => off()); };
  }, []);

  const say = useCallback((report: MoveReport, name: string) => {
    // A meeting that was in the folder already did not move.
    const moved = report.moved.filter((m) => m.path !== m.from_path);
    const title = moved.length === 1 ? list.current.find((m) => m.path === moved[0].from_path || m.path === moved[0].path)?.title : undefined;
    const text = moveText({ ...report, moved }, name, title);
    if (text) setUndo({ text, moved, bad: moved.length === 0 && report.failed.length > 0 });
  }, []);

  const move = useCallback(async (paths: string[], to: string) => {
    if (paths.length === 0) return;
    if (!started.current && to === HIDDEN) {
      const sure = await ask(FIRST_FOLDER_TEXT, { title: "Hide this meeting?", kind: "info", okLabel: "Hide", cancelLabel: "Cancel" });
      if (!sure) return;
    }
    setUndo(null);
    try {
      const report = await api.moveMeetings(paths, to);
      say(report, to === "back" ? "the list" : placeName(folders.current, to));
    } catch (e) {
      notify(errorText(e), "error");
    }
    await reload();
  }, [notify, reload, say]);

  const putBack = async () => {
    const moved = undo?.moved ?? [];
    setUndo(null);
    try {
      const report = await api.undoMoves(moved);
      if (report.failed.length > 0) notify(report.failed[0].error, "error");
    } catch (e) {
      notify(errorText(e), "error");
    }
    await reload();
  };

  const openMenu = useCallback((paths: string[], from: string, at: { x: number; y: number }) => setMenu({ paths, from, at }), []);
  const newFolder = useCallback((paths: string[] = []) => setDialog({ kind: "new", paths }), []);
  const editFolder = useCallback((id: string) => setDialog({ kind: "edit", id }), []);
  const value = useMemo<Folders>(() => ({ ...state, place, setPlace, move, openMenu, newFolder, editFolder, reload }), [state, place, move, openMenu, newFolder, editFolder, reload]);
  const editing = dialog?.kind === "edit" ? state.folders.find((f) => f.id === dialog.id) : undefined;

  return (
    <Context.Provider value={value}>
      {children}
      {menu && <MoveMenu {...menu} onClose={() => setMenu(null)} />}
      {dialog && (dialog.kind === "new" || editing) && (
        <FolderDialog
          folder={editing ?? null}
          first={!state.started}
          progress={progress}
          onClose={() => setDialog(null)}
          onChanged={reload}
          onCreated={(id) => {
            if (dialog.kind === "new" && dialog.paths.length > 0) move(dialog.paths, id);
            else setPlace(id);
          }}
          onReport={say}
          notify={notify}
        />
      )}
      {progress && !undo && !dialog && <div className="toast" role="status">{progressText(progress)}</div>}
      {undo && (
        <div className={`toast${undo.bad ? " toast-error" : ""}`} role="status">
          {undo.text}
          {undo.moved.length > 0 && <button className="toast-action" onClick={putBack}>Undo</button>}
        </div>
      )}
    </Context.Provider>
  );
}

/** The colour of a place. Not sorted and Hidden have an outline and no colour. */
export function Dot({ color, open }: { color?: string; open?: boolean }) {
  return <i className={`folder-dot${open ? " open" : ""}`} style={color ? { background: colorVar(color) } : undefined} aria-hidden />;
}

/** The folder of the open meeting, as one part of the line with the facts. A small square has
 * the colour, and the name is plain text: coloured text means a speaker (D112). A click opens
 * the places. */
export function FolderChip({ path, folder }: { path: string; folder: string }) {
  const { started, folders, openMenu } = useFolders();
  if (!started) return null;
  const own = folders.find((f) => f.id === folder);
  const name = placeName(folders, folder);
  return (
    <span className="folder-part">
      <button
        className="folder-chip"
        aria-haspopup="menu"
        aria-label={`Folder: ${name}. Move this meeting`}
        title="Move this meeting to another folder"
        onClick={(e) => {
          e.stopPropagation();
          const r = e.currentTarget.getBoundingClientRect();
          openMenu([path], folder, { x: r.left, y: r.bottom + 4 });
        }}
      >
        <Dot color={own?.color} open={!own} />
        <span className="folder-chip-name">{name}</span>
      </button>
    </span>
  );
}
