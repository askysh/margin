// Light or dark. The page follows the computer, and the button in the top bar sets the other one. The choice
// stays in this browser only. A choice that is the same as the computer's is not kept, so the page follows again.
// This runs before the page shows, so a chosen theme does not flash.

const root = document.documentElement;
const system = matchMedia("(prefers-color-scheme: dark)");
const KEY = "theme";
const saved = () => { try { return localStorage.getItem(KEY); } catch { return null; } };
const isDark = () => (root.dataset.theme ?? (system.matches ? "dark" : "light")) === "dark";
const first = saved();
if (first === "dark" || first === "light") root.dataset.theme = first;

// The page is complete here. DOMContentLoaded is later: it waits for the script of the analytics server too,
// and the button must not wait for another server.
document.addEventListener("readystatechange", () => {
  const button = document.getElementById("theme");
  const colours = [...document.querySelectorAll('meta[name="theme-color"]')];
  const own = colours.map((m) => m.content); // light, dark
  const show = () => {
    const chosen = root.dataset.theme;
    const label = isDark() ? "Switch to light" : "Switch to dark";
    button.setAttribute("aria-label", label);
    button.title = label;
    colours.forEach((m, k) => { m.content = chosen ? own[chosen === "dark" ? 1 : 0] : own[k]; });
    // The dark picture of the app has a media query, which knows only the computer's setting.
    for (const source of document.querySelectorAll("picture source")) {
      source.media = chosen ? (chosen === "dark" ? "all" : "not all") : "(prefers-color-scheme: dark)";
    }
  };
  const change = () => {
    const next = isDark() ? "light" : "dark";
    const same = (next === "dark") === system.matches;
    if (same) delete root.dataset.theme; else root.dataset.theme = next;
    try { if (same) localStorage.removeItem(KEY); else localStorage.setItem(KEY, next); } catch { /* no storage: this page only */ }
    show();
  };
  button.hidden = false;
  button.addEventListener("click", () => {
    if (document.startViewTransition && !matchMedia("(prefers-reduced-motion: reduce)").matches) document.startViewTransition(change);
    else change();
  });
  system.addEventListener("change", show);
  show();
}, { once: true });
