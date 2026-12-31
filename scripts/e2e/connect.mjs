// "Connect Claude" in the real UI (D113): headless WebKit, the real backend
// (`margin --dev serve`) in a sandbox, and the stand-in `claude` of the Rust tests
// (src-tauri/tests/fake/claude_mcp.rs). It needs no audio, no models and no sign-in, and it
// touches no Claude settings outside the sandbox.
//
//   bun run build && (cd src-tauri && cargo build)
//   node scripts/e2e/connect.mjs [--shots <dir>]
//
// The meetings are made up. --shots writes screenshots. E2E_BRIDGE_PORT, E2E_UI_PORT and
// CARGO_TARGET_DIR work as in run.mjs.
import { webkit } from "playwright";
import { spawn, execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const argv = process.argv.slice(2);
const shots = argv.includes("--shots") ? path.resolve(argv[argv.indexOf("--shots") + 1]) : null;
const exe = process.platform === "win32" ? ".exe" : "";
const port = { bridge: process.env.E2E_BRIDGE_PORT || "4663", ui: process.env.E2E_UI_PORT || "4292" };
const bridge = `http://127.0.0.1:${port.bridge}`;

const base = fs.mkdtempSync(path.join(os.tmpdir(), "margin-connect-"));
const home = path.join(base, "home");
const meetings = path.join(home, "Documents", "Meetings");
const claudeDir = path.join(home, ".local", "bin");
const desktopDir = process.platform === "darwin" ? path.join(home, "Library", "Application Support", "Claude") : path.join(home, "AppData", "Roaming", "Claude");
const desktopFile = path.join(desktopDir, "claude_desktop_config.json");
for (const dir of [claudeDir, meetings, desktopDir, path.join(base, "margin")]) fs.mkdirSync(dir, { recursive: true });
fs.writeFileSync(path.join(base, "margin", "prefs.json"), JSON.stringify({ onboarding_complete: true, mute_cues: true }));
execFileSync("rustc", ["--edition", "2021", "-o", path.join(claudeDir, `claude${exe}`), path.join(root, "src-tauri/tests/fake/claude_mcp.rs")]);
for (const [dir, email, org] of [[".claude", "maya@example.org", ""], [".claude-work", "maya@example.com", "Example"]]) {
  fs.mkdirSync(path.join(home, dir), { recursive: true });
  fs.writeFileSync(path.join(home, dir, ".claude.json"), "{}");
  fs.writeFileSync(path.join(home, dir, "who"), `${email}\n${org}\n`);
}
const meeting = (title, date) => `---\ntitle: ${title}\ntype: meeting\ndate: ${date}\nduration: 25m\nattendees:\n- Maya Chen\n- Daniel Okafor\n---\n\n## Summary\n\n- We agreed on the next step.\n\n## Transcript\n\n[SPEAKER_0 0:00] Let us start.\n`;
fs.writeFileSync(path.join(meetings, "2026-12-22-roadmap.md"), meeting("Roadmap review", "2026-12-22T15:00:00+00:00"));
fs.writeFileSync(path.join(meetings, "2026-12-21-weekend.md"), meeting("Weekend plans", "2026-12-21T18:00:00+00:00"));
fs.writeFileSync(desktopFile, JSON.stringify({ mcpServers: { minutes: { command: "npx", args: ["-y", "minutes-mcp"] } } }, null, 2) + "\n");

const env = { ...process.env, HOME: home, USERPROFILE: home, APPDATA: path.join(home, "AppData", "Roaming"), LOCALAPPDATA: path.join(home, "AppData", "Local"), MARGIN_HOME: path.join(base, "margin") };
// Only the stand-in is on the PATH, so the real `claude` can never start.
for (const k of Object.keys(env)) if (/^path$/i.test(k) || /^(CLAUDE|ANTHROPIC)/i.test(k)) delete env[k];
env.PATH = [claudeDir, "/usr/bin", "/bin"].join(path.delimiter);
const bin = path.join(process.env.CARGO_TARGET_DIR || path.join(root, "src-tauri/target"), "debug", `margin${exe}`);
const procs = [
  spawn(bin, ["--dev", "serve", port.bridge], { env, stdio: "ignore" }),
  spawn(process.execPath, [path.join(root, "node_modules/vite/bin/vite.js"), "preview", "--port", port.ui, "--strictPort"], { cwd: root, stdio: "ignore" }),
];

let passed = 0;
const failures = [];
function check(name, ok, detail = "") {
  if (ok) passed++;
  else failures.push(`${name}${detail ? `: ${detail}` : ""}`);
  console.log(`${ok ? "ok  " : "FAIL"} ${name}${ok || !detail ? "" : `: ${detail}`}`);
}
async function backend(cmd, args = {}) {
  const r = await (await fetch(`${bridge}/invoke`, { method: "POST", body: JSON.stringify({ cmd, args }) })).json();
  if (!r.ok) throw new Error(`${cmd}: ${r.error}`);
  return r.value;
}
async function until(what, look) {
  for (let i = 0; i < 100; i++) {
    const v = await Promise.resolve().then(look).catch(() => null);
    if (v) return v;
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error(`timed out: ${what}`);
}

/** Start an entry as a Claude program does, and ask for the meetings. */
function readAsClaude(entry) {
  const call = JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: "list_meetings", arguments: {} } });
  const out = execFileSync(entry.command, entry.args, { env: { ...env, ...entry.env }, input: `${call}\n`, encoding: "utf8" });
  return JSON.parse(out).result;
}
const codeEntries = () => JSON.parse(fs.readFileSync(path.join(home, ".claude-work", ".claude.json"), "utf8")).mcpServers || {};
const desktopEntries = () => JSON.parse(fs.readFileSync(desktopFile, "utf8")).mcpServers;

const browser = await webkit.launch();
try {
  await until("the bridge", () => backend("boot"));
  await until("the page server", async () => (await fetch(`http://localhost:${port.ui}`)).ok);
  const { claude_path: found } = await backend("summary_backends");
  if (!found?.startsWith(home)) throw new Error(`Margin found another claude than the stand-in: ${found}`);
  const settings = (await backend("boot")).settings;
  await backend("save_settings", { settings: { ...settings, output_dir: meetings, summary_engine: "none", user_name: "Maya Chen" } });
  const work = await backend("create_folder", { name: "Work", color: "clay" });
  const personal = await backend("create_folder", { name: "Personal", color: "blue" });
  await backend("set_folder_claude", { id: work.id, account: { config_dir: path.join(home, ".claude-work") } });
  await backend("move_meetings", { paths: [path.join(meetings, "2026-12-22-roadmap.md")], to: work.id });
  await backend("move_meetings", { paths: [path.join(meetings, "2026-12-21-weekend.md")], to: personal.id });

  const page = await openPage("light");
  const settingsOf = async (p, name) => {
    await p.locator(".folder-row").filter({ hasText: name }).hover();
    await p.locator(".folder-row").filter({ hasText: name }).locator(".folder-edit").click();
    await p.getByRole("dialog").waitFor();
  };
  const connect = page.locator("fieldset.connect");

  await settingsOf(page, "Personal");
  check("a folder with No Claude has no button", await connect.getByText("Choose a Claude account and save").isVisible() && (await connect.getByRole("button").count()) === 0);
  await page.getByRole("button", { name: "Cancel" }).click();

  await settingsOf(page, "Work");
  await connect.getByRole("button", { name: "Connect Claude Code…" }).waitFor();
  check("both programs have a button", await connect.getByRole("button", { name: "Connect Claude Desktop…" }).isVisible());
  check("the old entry is named", await page.getByText("can read every meeting").first().isVisible());
  await connect.getByRole("button", { name: "Connect Claude Code…" }).click();
  await connect.locator(".connect-plan").waitFor();
  check("the plan says what happens, and nothing happened yet", (await connect.locator(".connect-plan").innerText()).includes("leaves this computer") && Object.keys(codeEntries()).length === 0);
  await connect.scrollIntoViewIfNeeded();
  await shoot(page, "connect-1-plan-code-light");
  await connect.getByRole("button", { name: "Connect", exact: true }).click();
  await connect.getByText("Connected to Claude Code").waitFor();
  check("connected, with the account", (await connect.innerText()).includes("(maya@example.com)") && (await connect.innerText()).includes("Claude has read nothing yet."));
  const entry = codeEntries()["margin-work"];
  const answer = readAsClaude(entry);
  check("the entry reads Work only", answer.content[0].text.includes("Roadmap review") && !answer.content[0].text.includes("Weekend"), answer.content[0].text);
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await connect.getByText("Last read: today").waitFor();
  check("the last read shows", true);

  await connect.getByRole("button", { name: "Connect Claude Desktop…" }).click();
  await connect.locator(".connect-plan").waitFor();
  check("Claude Desktop asks for a confirm", await connect.getByRole("button", { name: "Connect anyway" }).isVisible() && (await connect.locator(".connect-plan").innerText()).includes("cannot see which account"));
  await connect.scrollIntoViewIfNeeded();
  await page.locator(".folder-dialog").evaluate((d) => (d.scrollTop = d.scrollHeight));
  await connect.locator(".connect-plan").scrollIntoViewIfNeeded();
  await shoot(page, "connect-2-plan-desktop-light");
  await connect.getByRole("button", { name: "Connect anyway" }).click();
  await connect.getByText("Connected to Claude Desktop").waitFor();
  check("the old entry of the config stays until asked", "minutes" in desktopEntries() && "margin-work" in desktopEntries());
  await connect.scrollIntoViewIfNeeded();
  await shoot(page, "connect-3-connected-light");

  await page.getByRole("button", { name: "Remove…" }).click();
  await until("the old entry is gone", () => !("minutes" in desktopEntries()));
  check("the old entry goes on a yes", "margin-work" in desktopEntries());

  const dark = await openPage("dark");
  await settingsOf(dark, "Work");
  await dark.locator("fieldset.connect").getByText("Connected to Claude Desktop").waitFor();
  await dark.locator("fieldset.connect").scrollIntoViewIfNeeded();
  await shoot(dark, "connect-4-connected-dark");

  // Claude Desktop has one sign-in, so a folder with another account cannot join it.
  await backend("set_folder_claude", { id: personal.id, account: { config_dir: null } });
  const other = await openPage("light");
  await settingsOf(other, "Personal");
  const refused = other.locator("fieldset.connect");
  await refused.getByRole("button", { name: "Connect Claude Desktop…" }).click();
  await refused.getByText("one account would read both folders").waitFor();
  check("a second account in Claude Desktop is refused, with the reason", (await refused.innerText()).includes("Disconnect Claude Desktop in the settings of “Work” first") && (await refused.locator(".connect-plan").count()) === 0 && Object.keys(desktopEntries()).length === 1);
  await refused.scrollIntoViewIfNeeded();
  await shoot(other, "connect-6-two-accounts-light");

  // Disconnect both.
  for (const name of ["Claude Code", "Claude Desktop"]) {
    await connect.locator(".connect-link").filter({ hasText: name }).getByRole("button", { name: "Disconnect" }).click();
    await connect.getByRole("button", { name: `Connect ${name}…` }).waitFor();
  }
  check("Disconnect removes both entries", !("margin-work" in codeEntries()) && !("margin-work" in desktopEntries()));
  check("an entry that stays behind reads nothing", readAsClaude(entry).isError === true);

  // Settings → Claude points to the folder settings, and has no snippet.
  fs.writeFileSync(desktopFile, JSON.stringify({ mcpServers: { minutes: { command: "npx", args: ["-y", "minutes-mcp"] } } }, null, 2) + "\n");
  const second = await openPage("light");
  await second.getByRole("button", { name: "Settings", exact: true }).click();
  await second.getByRole("navigation", { name: "Settings sections" }).getByRole("button", { name: "Claude", exact: true }).click();
  await second.getByText("Connect Claude to a folder").waitFor();
  await second.getByText("can read every meeting").waitFor();
  check("Settings → Claude has a pointer and no snippet", (await second.locator(".code").count()) === 0 && await second.getByText("claude.ai on the web").isVisible());
  await shoot(second, "connect-5-claude-light");

  for (const p of [page, dark, second]) check("no command failed", p.__errors.length === 0, p.__errors.join(" | "));
} catch (e) {
  failures.push(String(e));
  console.log("FAIL", e);
  for (const ctx of browser.contexts()) for (const p of ctx.pages()) if (shots) await p.screenshot({ path: path.join(shots, "failure.png") }).catch(() => {});
} finally {
  await browser.close();
  for (const p of procs) p.kill();
  await new Promise((r) => setTimeout(r, 300));
  fs.rmSync(base, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
}
console.log(`\n${passed} passed, ${failures.length} failed`);
process.exit(failures.length ? 1 : 0);

async function openPage(scheme) {
  const ctx = await browser.newContext({ viewport: { width: 1180, height: 760 }, deviceScaleFactor: 2, colorScheme: scheme });
  const page = await ctx.newPage();
  page.__errors = [];
  page.on("pageerror", (e) => page.__errors.push(String(e)));
  await page.route(`${bridge}/invoke`, async (route) => {
    const { cmd } = JSON.parse(route.request().postData() || "{}");
    // Core keeps the saved voices in the real profile folder on Windows.
    if (cmd === "list_voices") return route.fulfill({ status: 200, headers: { "Access-Control-Allow-Origin": "*" }, body: JSON.stringify({ ok: true, value: [] }) });
    const response = await route.fetch().catch(() => null);
    if (!response) return;
    const body = await response.json().catch(() => ({ ok: true }));
    if (!body.ok) page.__errors.push(`${cmd}: ${body.error}`);
    await route.fulfill({ response }).catch(() => {});
  });
  await page.addInitScript(`window.__E2E_BRIDGE__ = "${bridge}";`);
  await page.addInitScript({ path: path.join(root, "scripts/e2e/bridge-shim.js") });
  await page.goto(`http://localhost:${port.ui}`);
  await page.locator("[data-meeting]").first().waitFor({ timeout: 15000 });
  return page;
}

async function shoot(page, name) {
  if (!shots) return;
  fs.mkdirSync(shots, { recursive: true });
  await page.waitForTimeout(250);
  await page.screenshot({ path: path.join(shots, `${name}.png`), animations: "disabled" });
}
