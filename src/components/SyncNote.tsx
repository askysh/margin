import { useEffect, useState } from "react";
import { api } from "../api";
import { syncNote, type SyncService } from "../sync";

/** A calm note for a meetings folder that a service syncs: OneDrive on Windows, and iCloud
 * Drive on macOS, including the "Desktop & Documents Folders" sync that keeps the path of
 * Documents. The default folder is in Documents, so it is the usual case. The audio of each
 * meeting then leaves the computer too. The note says so and lets the user choose another
 * folder. It shows nothing for any other folder. */
export function SyncNote({ dir, onChoose, className }: { dir: string; onChoose: () => void; className: string }) {
  const [service, setService] = useState<SyncService | null>(null);
  useEffect(() => {
    let current = true;
    api.folderSyncService(dir).then((found) => current && setService(found)).catch(() => current && setService(null));
    return () => {
      current = false;
    };
  }, [dir]);
  if (!service) return null;
  return (
    <span className={`onedrive-note ${className}`} role="note">
      {syncNote(service)}{" "}
      <button type="button" className="link-btn" onClick={onChoose}>Choose another folder</button>
    </span>
  );
}
