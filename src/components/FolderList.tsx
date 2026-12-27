import { ALL, counts, HIDDEN, NOT_SORTED, type Place } from "../folders";
import type { MeetingSummary } from "../api";
import { Dot, useFolders } from "./Folders";

/** The places over the list of meetings: All meetings, the folders, Not sorted and Hidden.
 * Without folders, only a quiet "New folder". A click opens the home page of the place (D140).
 * Each row is a target for a drag (`data-place`). */
export function FolderList({ meetings, searching, onOpen }: { meetings: MeetingSummary[]; searching: boolean; onOpen: (p: Place) => void }) {
  const { started, folders, place, newFolder, editFolder } = useFolders();
  const n = counts(meetings);
  const add = <button className="folder-new" onClick={() => newFolder()}>+ New folder</button>;
  if (!started || (folders.length === 0 && !n.get(HIDDEN))) return <div className="folders is-quiet">{add}</div>;

  // A search everywhere shows as All meetings. A search in a folder keeps the folder.
  const now = searching ? ALL : place;
  const row = (id: Place, name: string, color?: string) => (
    <div key={id} className={`folder-row${now === id ? " selected" : ""}`} data-place={id === ALL ? undefined : id}>
      <button className="folder-open" aria-current={now === id ? "true" : undefined} onClick={() => onOpen(id)} onContextMenu={(e) => { e.preventDefault(); if (color) editFolder(id); }}>
        <Dot color={color} open={id === NOT_SORTED || id === HIDDEN} />
        <span className="folder-name">{name}</span>
      </button>
      {color && <button className="folder-edit" aria-label={`Settings of ${name}`} title="Folder settings" onClick={() => editFolder(id)}>⋯</button>}
      <span className="folder-count mono" aria-label={`${n.get(id) ?? 0} meetings`}>{n.get(id) ?? 0}</span>
    </div>
  );
  return (
    <nav className="folders" aria-label="Folders">
      {row(ALL, "All meetings")}
      {folders.map((f) => row(f.id, f.name, f.color))}
      {folders.length > 0 && row(NOT_SORTED, "Not sorted")}
      {row(HIDDEN, "Hidden")}
      {add}
    </nav>
  );
}
