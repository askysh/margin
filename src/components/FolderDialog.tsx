import { useEffect, useRef, useState } from "react";
import { ask } from "@tauri-apps/plugin-dialog";
import { api, errorText, type ClaudeAccounts, type Folder, type MoveReport } from "../api";
import { COLORS, colorVar, FIRST_FOLDER_TEXT, freeColor, parseRules, progressText, type MoveProgress } from "../folders";
import { accountLabel, AddAccount } from "./ClaudeAccounts";
import { ConnectClaude, OldEntries } from "./ConnectClaude";
import { useFolders } from "./Folders";
import { keepFocusIn } from "./ResetDialog";
import { APP_NAME } from "../platform";

const NO_CLAUDE = "none";
/** An option's value: the config folder, with a mark, because the default account has none. */
const keyOf = (dir: string | null) => (dir === null ? "default" : `dir:${dir}`);

interface Props {
  /** Null makes a new folder. */
  folder: Folder | null;
  /** This is the first one, so the dialog says what changes. */
  first: boolean;
  /** How far a long move is, while "Sort them now" runs. */
  progress: MoveProgress | null;
  onClose: () => void;
  onChanged: () => Promise<void>;
  onCreated: (id: string) => void;
  onReport: (report: MoveReport, name: string) => void;
  notify: (t: string, tone?: "info" | "error") => void;
}

/** Make a folder, or change one: name, colour, home page, Claude account and rules. */
export function FolderDialog({ folder, first, progress, onClose, onChanged, onCreated, onReport, notify }: Props) {
  const { folders } = useFolders();
  const [name, setName] = useState(folder?.name ?? "");
  const [color, setColor] = useState(() => folder?.color ?? freeColor(folders));
  const [onHome, setOnHome] = useState(folder?.on_home ?? true);
  const [rules, setRules] = useState(folder?.rules.join(", ") ?? "");
  const [account, setAccount] = useState(folder?.claude ? keyOf(folder.claude.config_dir) : NO_CLAUDE);
  const [touched, setTouched] = useState(false);
  const [list, setList] = useState<ClaudeAccounts | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // After new rules: the meetings in Not sorted that they match.
  const [sort, setSort] = useState<{ id: string; name: string; count: number } | null>(null);
  // A folder that was made while a later step failed: the next Save changes it.
  const made = useRef<Folder | null>(folder);
  const explain = useRef(first && !folder);

  const loadAccounts = () => {
    setList(null);
    api.claudeAccounts().then(setList).catch(() => setList({ installed: false, accounts: [], add: "" }));
  };
  useEffect(loadAccounts, []);

  const save = async () => {
    setBusy(true);
    setError(null);
    try {
      const old = made.current;
      let id = old?.id;
      if (!old) {
        const f = await api.createFolder(name, color);
        made.current = f;
        id = f.id;
      } else {
        if (name.trim() !== old.name) await api.renameFolder(old.id, name);
        if (color !== old.color) await api.setFolderColor(old.id, color);
        made.current = { ...old, name: name.trim(), color };
      }
      if (onHome !== made.current!.on_home) {
        await api.setFolderOnHome(id!, onHome);
        made.current = { ...made.current!, on_home: onHome };
      }
      const now = made.current!;
      const wanted = parseRules(rules);
      const newRules = wanted.some((r) => !now.rules.includes(r));
      if (newRules || wanted.length !== now.rules.length) {
        await api.setFolderRules(id!, wanted);
        made.current = { ...now, rules: wanted };
      }
      if (touched) {
        const chosen = list?.accounts.find((a) => keyOf(a.config_dir) === account);
        await api.setFolderClaude(id!, chosen ? { config_dir: chosen.config_dir } : null);
        setTouched(false);
      }
      await onChanged();
      if (!folder) onCreated(id!);
      const count = newRules ? await api.folderMatches(id!).catch(() => 0) : 0;
      if (count > 0) setSort({ id: id!, name: now.name, count });
      else onClose();
    } catch (e) {
      setError(errorText(e));
      await onChanged();
    } finally {
      setBusy(false);
    }
  };

  const sortNow = async () => {
    if (!sort) return;
    setBusy(true);
    try {
      onReport(await api.sortIntoFolder(sort.id), sort.name);
    } catch (e) {
      notify(errorText(e), "error");
    }
    await onChanged();
    onClose();
  };

  const remove = async () => {
    if (!folder) return;
    const sure = await ask("Its meetings go to Not sorted, where no Claude account can read them. Nothing goes to the Trash. The Ask conversation about the folder is deleted.", {
      title: `Delete the folder “${folder.name}”?`, kind: "warning", okLabel: "Delete folder", cancelLabel: "Cancel",
    });
    if (!sure) return;
    try {
      const r = await api.deleteFolder(folder.id);
      onReport({ ...r, moved: [] }, "Not sorted");
      if (r.failed.length === 0) notify(`Deleted the folder “${folder.name}”.`);
    } catch (e) {
      notify(errorText(e), "error");
    }
    await onChanged();
    onClose();
  };

  const accounts = list?.accounts ?? [];
  const kept = folder?.claude;
  const keptNow = kept && accounts.find((a) => a.config_dir === kept.config_dir);
  // The CLI reports someone else for the account of this folder.
  const changed = !touched && keptNow && keptNow.email !== kept.email;
  const title = sort ? "Sort the meetings you already have?" : folder ? "Folder settings" : "New folder";

  return (
    <div
      className="dialog-backdrop"
      onKeyDown={(e) => {
        if (e.key === "Tab") return keepFocusIn(e);
        if (e.key !== "Escape" || busy) return;
        e.preventDefault();
        onClose();
      }}
    >
      <form className="dialog folder-dialog" role="dialog" aria-modal="true" aria-labelledby="folder-title" onSubmit={(e) => { e.preventDefault(); if (sort) sortNow(); else if (name.trim() && !busy) save(); }}>
        <h1 id="folder-title">{title}</h1>
        {sort ? (
          <>
            <p>{sort.count === 1 ? "1 meeting" : `${sort.count} meetings`} in Not sorted {sort.count === 1 ? "has" : "have"} an invite that matches the rules of “{sort.name}”. You can undo this.</p>
            {progress && <p role="status">{progressText(progress)}</p>}
            <div className="dialog-actions">
              <button type="button" className="btn btn-quiet" onClick={onClose} disabled={busy}>Not now</button>
              <button type="submit" className="btn btn-primary" disabled={busy} autoFocus>{sort.count === 1 ? "Sort 1 meeting" : `Sort ${sort.count} meetings`}</button>
            </div>
          </>
        ) : (
          <>
            {explain.current && <p>{FIRST_FOLDER_TEXT}</p>}
            <div className="folder-field">
              <label className="field-label" htmlFor="folder-name">Name</label>
              <input id="folder-name" className="field" value={name} onChange={(e) => setName(e.target.value)} placeholder="For example, Work" autoFocus maxLength={60} />
            </div>
            <div className="folder-field">
              <span className="field-label" id="folder-color">Color</span>
              <div className="folder-colors" role="radiogroup" aria-labelledby="folder-color">
                {COLORS.map((c) => (
                  <label key={c} title={c}>
                    <input type="radio" name="folder-color" value={c} checked={color === c} onChange={() => setColor(c)} aria-label={c} />
                    <span style={{ background: colorVar(c) }} />
                  </label>
                ))}
              </div>
            </div>
            <div className="folder-field">
              <label className="folder-switch">
                <span className="field-label">Show on the home page</span>
                <input type="checkbox" role="switch" className="switch" checked={onHome} onChange={(e) => setOnHome(e.target.checked)} aria-describedby="folder-home-help" />
              </label>
              <p className="folder-help" id="folder-home-help">Off leaves its meetings and calendar events out of the home page of All meetings.</p>
            </div>
            <div className="folder-field">
              <label className="field-label" htmlFor="folder-account">Claude account</label>
              <select id="folder-account" className="field set-select" value={account} disabled={!list} onChange={(e) => { setAccount(e.target.value); setTouched(true); }} aria-describedby="folder-account-help">
                <option value={NO_CLAUDE}>No Claude</option>
                {!list && account !== NO_CLAUDE && <option value={account}>{kept?.email}</option>}
                {accounts.map((a) => (
                  <option key={keyOf(a.config_dir)} value={keyOf(a.config_dir)} disabled={a.state !== "ok"}>{accountLabel(a)}</option>
                ))}
              </select>
              <p className="folder-help" id="folder-account-help">
                {!list ? "Checking your Claude accounts…"
                  : !list.installed ? "Claude Code is not installed. Get it from claude.com/claude-code."
                  : account === NO_CLAUDE ? "Claude writes no summaries here, and Ask cannot read this folder."
                  : "Only this account can read the folder. It writes the summaries and answers in Ask."}
              </p>
              {changed && <p className="folder-help folder-warn" role="alert">This folder was set to {kept.email}. {keptNow.email ? `Claude is now signed in as ${keptNow.email} there` : "That account is not signed in now"}, so {APP_NAME} does not use it. Choose an account again.</p>}
              {list?.installed && <AddAccount command={list.add} onAgain={loadAccounts} notify={notify} />}
            </div>
            {folder && (
              <>
                <ConnectClaude folder={folder.id} hasAccount={!!folder.claude} unsaved={touched} notify={notify} />
                <OldEntries notify={notify} inDialog />
              </>
            )}
            <div className="folder-field">
              <label className="field-label" htmlFor="folder-rules">Put a meeting here when one of these is invited</label>
              <input id="folder-rules" className="field" value={rules} onChange={(e) => setRules(e.target.value)} placeholder="@example.com, maya@example.com" spellCheck={false} aria-describedby="folder-rules-help" />
              <p className="folder-help" id="folder-rules-help">This works for meetings that you start from the message of {APP_NAME}, and when you say yes to “Is this…?”. A recording that you start yourself stays in Not sorted. If two folders match, the meeting stays in Not sorted. Settings → Calendar can also choose a folder for a whole calendar.</p>
            </div>
            {error && <p className="folder-help folder-warn" role="alert">{error}</p>}
            <div className="dialog-actions">
              {folder && <button type="button" className="link-btn danger folder-delete" onClick={remove} disabled={busy}>Delete folder…</button>}
              <button type="button" className="btn btn-quiet" onClick={onClose} disabled={busy}>Cancel</button>
              <button type="submit" className="btn btn-primary" disabled={busy || !name.trim()}>{folder ? "Save" : "Create folder"}</button>
            </div>
          </>
        )}
      </form>
    </div>
  );
}
