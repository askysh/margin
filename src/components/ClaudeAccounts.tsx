import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, errorText, type ClaudeAccount, type ClaudeAccounts as Accounts } from "../api";
import { copyText, tildify } from "../util";
import { APP_NAME, isWindows, keys } from "../platform";
import { useFolders } from "./Folders";
import { Card, Row } from "./SettingsRows";

type Notify = (t: string, tone?: "info" | "error") => void;

/** "maya@example.com (Example)", or the config folder of an account with no email to show. */
export function accountLabel(a: ClaudeAccount): string {
  const where = a.config_dir ? tildify(a.config_dir) : "the default account";
  if (!a.email) return `${where} (${a.state === "signed-out" ? "signed out" : "not known"})`;
  // A personal organization is named after the email.
  return a.org_name && !a.org_name.includes(a.email) ? `${a.email} (${a.org_name})` : a.email;
}

/** How to sign in to one more account. The CLI does it, in the browser. */
export function AddAccount({ command, onAgain, notify }: { command: string; onAgain: () => void; notify: Notify }) {
  const [shown, setShown] = useState(false);
  if (!shown) return <button type="button" className="link-btn folder-add" onClick={() => setShown(true)}>Add another account…</button>;
  return (
    <div className="folder-add">
      <p className="folder-help">Run this in {isWindows ? "PowerShell" : "Terminal"} and sign in with the other account. Claude Code keeps the sign-in. {APP_NAME} never sees it.</p>
      <pre className="code">{command}</pre>
      <div className="row-actions">
        <button type="button" className="btn btn-quiet" onClick={async () => notify((await copyText(command)) ? "Copied." : `Couldn't copy. Select the text and press ${keys("⌘C", "Ctrl+C")}.`)}>Copy</button>
        <button type="button" className="btn btn-quiet" onClick={onAgain}>Check again</button>
      </div>
    </div>
  );
}

/** Settings → Summaries: which account is which, and the folders that use it. */
export function ClaudeAccountsCard({ notify }: { notify: Notify }) {
  const { started, folders } = useFolders();
  const [list, setList] = useState<Accounts | null>(null);
  const load = () => {
    setList(null);
    api.claudeAccounts().then(setList).catch(() => {});
  };
  useEffect(load, []);
  const addDir = async () => {
    const dir = await open({ directory: true, multiple: false, title: "Choose a Claude Code config folder" });
    if (typeof dir !== "string") return;
    try {
      await api.addClaudeDir(dir);
      load();
    } catch (e) {
      notify(errorText(e), "error");
    }
  };
  if (list && !list.installed) return null;
  const usedBy = (a: ClaudeAccount) => folders.filter((f) => f.claude && f.claude.config_dir === a.config_dir && f.claude.email === a.email).map((f) => f.name);
  return (
    <Card
      title="Claude accounts"
      note={started ? "Each folder has its own Claude setting. Right-click a folder to change it." : `${APP_NAME} uses the default account for all meetings. With folders, each folder has its own.`}
    >
      {!list && <Row title="Checking your Claude accounts…" />}
      {list?.accounts.map((a) => {
        const names = usedBy(a);
        const where = a.config_dir ? tildify(a.config_dir) : "Default account";
        return (
          <Row
            key={a.config_dir ?? ""}
            title={a.email ? accountLabel(a) : where}
            help={a.email ? where : <>{a.message} {a.state === "signed-out" && <>To sign in, run <span className="path">{a.sign_in}</span></>}</>}
          >
            <span className="set-value">{names.length > 0 ? names.join(", ") : started ? "No folder" : ""}</span>
          </Row>
        );
      })}
      {list && (
        <div className="set-pad">
          <AddAccount command={list.add} onAgain={load} notify={notify} />
          <button type="button" className="link-btn folder-add" onClick={addDir}>Use a config folder in another place…</button>
        </div>
      )}
    </Card>
  );
}
