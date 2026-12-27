// Builds the site into site/dist: `bun site/build.mjs`. No framework and no packages: Bun turns PRIVACY.md
// into the privacy page, so the repository and the site always have the same policy.
//
// The download links go to the files of the latest release, by name. The build asks GitHub for it, or
// takes `--version 0.0.16`. Without an answer the links go to the page of the latest release.

import fs from "node:fs";
import path from "node:path";

const here = import.meta.dirname;
const root = path.join(here, "..");
const out = path.join(here, "dist");
const REPO = "https://github.com/askysh/margin";
const SITE_URL = (process.env.SITE_URL || "https://margin.akashmishra.com").replace(/\/$/, "");
const read = (...p) => fs.readFileSync(path.join(...p), "utf8").replaceAll("\r\n", "\n");
const at = process.argv.indexOf("--version");

async function latest() {
  if (at > 0) return process.argv[at + 1];
  const headers = process.env.GITHUB_TOKEN ? { authorization: `Bearer ${process.env.GITHUB_TOKEN}` } : {};
  const answer = await fetch("https://api.github.com/repos/askysh/margin/releases/latest", { headers }).catch(() => null);
  if (!answer?.ok) return null;
  const { tag_name, assets } = await answer.json();
  const version = tag_name.replace(/^v/, "");
  const names = assets.map((a) => a.name);
  for (const name of [`Margin-${version}.dmg`, `MarginNotes-setup-${version}.exe`]) {
    if (!names.includes(name)) throw new Error(`the release ${tag_name} has no ${name}`);
  }
  return version;
}

const version = await latest();
if (!version) console.warn("no answer from GitHub: the download links go to the release page");
const release = `${REPO}/releases/${version ? `tag/v${version}` : "latest"}`;
const file = (name) => (version ? `${REPO}/releases/download/v${version}/${name}` : release);

// The mark, from the drawing that the app uses.
const mark = /MARK: MarkGeometry =\s*(\{[\s\S]*?\});/.exec(read(root, "src/components/logoMark.ts"))[1];
const m = new Function(`return ${mark}`)();
const logo = (size, ink, rule) => `<svg xmlns="http://www.w3.org/2000/svg" width="${size}" height="${size}" viewBox="${m.viewBox}" aria-hidden="true"><rect x="${m.rule.x}" y="${m.rule.y}" width="${m.rule.width}" height="${m.rule.height}" rx="${m.rule.width / 2}" fill="${rule}"/><path d="${m.line}" fill="none" stroke="${ink}" stroke-width="${m.stroke}" stroke-linecap="round" stroke-linejoin="round"/></svg>`;

const fill = (text, values) => text.replace(/\{\{(\w+)\}\}/g, (_, key) => {
  if (!(key in values)) throw new Error(`no value for ${key}`);
  return values[key];
});
const always = {
  REPO, SITE_URL, RELEASE_URL: release, VERSION: version ?? "",
  MAC_URL: file(`Margin-${version}.dmg`), WINDOWS_URL: file(`MarginNotes-setup-${version}.exe`),
  LOGO: logo(30, "var(--ink)", "var(--rule)"),
};

function page(to, { title, description, content, rootPath }) {
  const values = { ...always, TITLE: title, DESCRIPTION: description, ROOT: rootPath, CANONICAL: `${SITE_URL}/${path.posix.dirname(to) === "." ? "" : `${path.posix.dirname(to)}/`}` };
  const html = fill(read(here, "layout.html"), { ...values, CONTENT: fill(content, values) });
  fs.mkdirSync(path.dirname(path.join(out, to)), { recursive: true });
  fs.writeFileSync(path.join(out, to), html);
}

function privacy() {
  const slug = (s) => s.toLowerCase().replace(/<[^>]+>/g, "").replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");
  const contents = [];
  const html = Bun.markdown.html(read(root, "PRIVACY.md"), { tables: true })
    .replace(/<h2>([\s\S]*?)<\/h2>/g, (_, text) => {
      contents.push(`<li><a href="#${slug(text)}">${text}</a></li>`);
      return `<h2 id="${slug(text)}">${text}</h2>`;
    })
    // A link to another file of the repository.
    .replace(/href="(?!https?:|mailto:|#)([^"]+)"/g, (_, to) => `href="${REPO}/blob/main/${to}"`);
  return `<article class="row doc"><div class="main">${html}</div><aside class="side"><nav class="contents" aria-label="On this page"><span class="label">On this page</span><ol>${contents.join("")}</ol></nav></aside></article>`;
}

fs.rmSync(out, { recursive: true, force: true });
fs.mkdirSync(path.join(out, "assets"), { recursive: true });
page("index.html", {
  title: "Margin: a notepad for calls and meetings",
  description: "Write notes in your words. Margin records the call, writes the transcript and learns who is who, on your own Mac or PC. Free and open source.",
  content: read(here, "index.html"), rootPath: "./",
});
page("privacy/index.html", { title: "Privacy policy of Margin", description: "What Margin reads, where it keeps it, and what leaves your computer.", content: privacy(), rootPath: "../" });
page("404.html", {
  title: "Page not found: Margin", description: "This page does not exist.", rootPath: `${new URL(SITE_URL).pathname.replace(/\/$/, "")}/`,
  content: `<section class="row"><div class="main"><h1>There is nothing on this page</h1><p class="lead">The address is wrong, or the page moved.</p><p><a class="btn btn-main" href="{{ROOT}}">Go to the front page</a></p></div><aside class="side"></aside></section>`,
});

const asset = (from, to) => fs.copyFileSync(path.join(root, from), path.join(out, "assets", to));
// The app has its dark colours only under the setting of the computer. The button of the site needs them by name too.
const tokens = read(root, "src/tokens.css");
const dark = /@media \(prefers-color-scheme: dark\) \{\s*:root:not\(\[data-theme="light"\]\) (\{[^}]*\})/.exec(tokens);
if (!dark) throw new Error("no dark colours in src/tokens.css");
fs.writeFileSync(path.join(out, "assets/site.css"), `${tokens}\n:root[data-theme="dark"] ${dark[1]}\n${read(here, "site.css")}`);
fs.copyFileSync(path.join(here, "theme.js"), path.join(out, "assets/theme.js"));
fs.copyFileSync(path.join(here, "site.js"), path.join(out, "assets/site.js"));
fs.writeFileSync(path.join(out, "assets/icon.svg"), logo(64, "#1c2430", "#3b7660").replace("<rect", '<style>@media (prefers-color-scheme: dark){path{stroke:#e3e8e1}rect{fill:#8cc2ac}}</style><rect'));
asset("node_modules/@fontsource-variable/recursive/files/recursive-latin-full-normal.woff2", "recursive.woff2");
asset("node_modules/@fontsource-variable/recursive/LICENSE", "recursive-license.txt");
asset("docs/images/social-preview.png", "social.png");
asset("docs/images/app-icon-light.png", "icon.png");
for (const f of fs.readdirSync(path.join(here, "assets"))) fs.copyFileSync(path.join(here, "assets", f), path.join(out, "assets", f));
fs.writeFileSync(path.join(out, "robots.txt"), `User-agent: *\nAllow: /\nSitemap: ${SITE_URL}/sitemap.xml\n`);
fs.writeFileSync(path.join(out, "sitemap.xml"), `<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9"><url><loc>${SITE_URL}/</loc></url><url><loc>${SITE_URL}/privacy/</loc></url></urlset>\n`);

// Every link to a file or an anchor of the site must have a target.
let wrong = 0;
for (const name of ["index.html", "privacy/index.html"]) {
  const html = read(out, name);
  for (const [, link] of html.matchAll(/(?:href|src|srcset)="([^"]+)"/g)) {
    if (/^(https?:|mailto:)/.test(link)) continue;
    const [to, anchor] = link.split("#");
    let target = path.join(out, path.dirname(name), to);
    if (!to) target = path.join(out, name);
    if (fs.existsSync(target) && fs.statSync(target).isDirectory()) target = path.join(target, "index.html");
    if (!fs.existsSync(target) || (anchor && !read(target).includes(`id="${anchor}"`))) { console.error(`${name}: no target for ${link}`); wrong++; }
  }
}
if (wrong) process.exit(1);
console.log(`site/dist is ready for ${SITE_URL}, version ${version ?? "unknown"}`);
