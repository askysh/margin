/** What differs between the macOS app and the Windows app (DECISIONS.md D61): the names
 * the app shows, the keys, and the features that the Windows build does not have yet.
 * Each macOS value is the text the app had before the Windows build. */

/** WebView2 on Windows says "Windows NT" in its user agent. WKWebView on macOS does not. */
export const isWindows = typeof navigator !== "undefined" && /Windows/i.test(navigator.userAgent);

/** The product name: the window, setup and About show it. */
export const APP_NAME = isWindows ? "Margin Notes" : "Margin";
/** As in "on this Mac". */
export const DEVICE = isWindows ? "PC" : "Mac";
export const OS_NAME = isWindows ? "Windows" : "macOS";
/** Where the icon lives while the window is closed. */
export const TRAY = isWindows ? "notification area" : "menu bar";
export const SHOW_IN_FILES = isWindows ? "Show in File Explorer" : "Show in Finder";
export const OS_SETTINGS = isWindows ? "Windows Settings" : "System Settings";
/** The key that setup calls "Return" on a Mac. */
export const ENTER_KEY = isWindows ? "Enter" : "Return";
/** The global shortcut, as shortcut.rs registers it. */
export const GLOBAL_SHORTCUT = isWindows ? "Ctrl+Alt+Shift+R" : "⌃⌥⌘R";

/** Start notes from my calendar reads the macOS calendar. Windows has no such switch yet. */
export const hasCalendar = !isWindows;
export const CALENDAR_TITLE = "Start notes from my calendar";
export const CALENDAR_HELP = `When a meeting on your calendar starts, Margin offers to start notes under its name. ${OS_NAME} asks to read your calendar when you switch this on.`;

/** Suggest recording when a call starts looks for open call apps. Zoom and Teams stay open
 * all day on Windows, so a list of open apps does not say that a call started (D104). */
export const hasCallSuggestions = !isWindows;
/** Core keeps recording through a long silence while a call app is open. It finds no call
 * app on Windows, so there the silence limit counts in a call too. */
export const keepsSilentCalls = !isWindows;
/** The recording chip and Apple Speech are macOS only for now. */
export const hasRecordingChip = !isWindows;
export const hasAppleSpeech = !isWindows;
/** Windows says "sign in" where macOS says "log in". */
export const LOGIN_TITLE = isWindows ? "Open Margin when you sign in" : "Open Margin when you log in";
/** Why the switch is off and cannot be turned on in Margin: Windows turned it off. */
export const LOGIN_BLOCKED = {
  user: "Windows has this turned off. Turn it on in Windows Settings, Apps, Startup.",
  policy: "Your organization turned this off in Windows.",
};
/** On Windows only the copy from the installer updates itself, and the Store updates the
 * Store package. The backend decides at run time (`UpdateStatus.supported`), and Settings
 * shows Updates only when it says yes. The macOS app always shows the section. */
export const updatesAlwaysShown = !isWindows;
/** Windows has no permission for system audio. */
export const hasSystemAudioPermission = !isWindows;
/** The Windows build runs Whisper on the graphics card, and Settings can turn that off.
 * The macOS build always uses the GPU of Apple Silicon. */
export const hasGpuSwitch = isWindows;

/** The label of an in-window shortcut: `keys("⌘⇧N", "Ctrl+Shift+N")`. */
export function keys(mac: string, windows: string): string {
  return isWindows ? windows : mac;
}

/** The modifier of the in-window shortcuts: ⌘ on macOS, Ctrl on Windows. AltGr on a
 * Windows keyboard is Ctrl+Alt, and it types characters, so Alt rules it out. */
export function hasModKey(e: { metaKey: boolean; ctrlKey: boolean; altKey: boolean }): boolean {
  return isWindows ? e.ctrlKey && !e.altKey : e.metaKey;
}

/** `dir` plus one more name, with the separator that `dir` already uses. */
export function joinPath(dir: string, name: string): string {
  return `${dir}${dir.includes("\\") ? "\\" : "/"}${name}`;
}
