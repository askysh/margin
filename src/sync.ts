/** The sync service that holds the meetings folder (D101). The backend names it in lower
 * case, and says nothing when the folder is not synced. */
export type SyncService = "onedrive" | "icloud";

/** The sentences of the note for a synced meetings folder. Plain facts: what leaves the
 * computer, what it costs, and the one thing that can go wrong. A user who does not want
 * this chooses another folder. */
export function syncNote(service: SyncService): string {
  if (service === "onedrive") return "This folder is in OneDrive. OneDrive can upload your recordings.";
  return (
    "This folder syncs to iCloud. Your meetings, their audio and the summaries leave this Mac and count against your iCloud storage. " +
    "A call keeps about 350 MB of audio for each hour, in three files. " +
    "Two Macs that edit the same meeting can make a conflict copy."
  );
}
