// Makes THIRD-PARTY-NOTICES.md: the licenses of everything that ships in Margin, on macOS
// and on Windows, and of the models that Margin downloads (DECISIONS.md D115).
//
//   bun install && bun scripts/third-party-notices.mjs            write the file
//   bun install && bun scripts/third-party-notices.mjs --check    fail when it is out of date
//
// Both forms fail for a license that is not on the list below. A release runs --check.
//
// What it reads:
//
// - Rust: `cargo metadata` for both release targets. Only normal dependencies, and no
//   procedural macros, because build and macro crates are not in the program.
// - JavaScript: the `dependencies` of package.json and what they need.
// - The code that no package manager knows: licenses/native/, and the models below.
//
// It needs cargo, node_modules, and for Windows crates that are not on disk, the network.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const OUT = path.join(root, "THIRD-PARTY-NOTICES.md");
const TARGETS = [
  { name: "macOS", triple: "aarch64-apple-darwin", features: [] },
  { name: "Windows", triple: "x86_64-pc-windows-msvc", features: ["--features", "vulkan"] },
];

/** A license of a library must be one of these. The order is the order of choice. */
const ALLOWED = ["MIT", "MIT-0", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "ISC", "Zlib", "0BSD", "Unlicense", "CC0-1.0", "BSL-1.0", "Unicode-3.0", "MPL-2.0", "CDLA-Permissive-2.0", "OFL-1.1"];
/** An exception to Apache-2.0 that only gives more rights. */
const EXCEPTIONS = ["LLVM-exception"];
/** A model is data that the user downloads. It can also ask for attribution. */
const ALLOWED_MODELS = [...ALLOWED, "CC-BY-4.0"];

/** Code in the app that no package manager names. `terms` marks a license that is not an
 * open source license: each one is here by name, and a new one needs a decision (D115). */
const NATIVE = [
  { name: "whisper.cpp and ggml", on: "macOS and Windows", license: "MIT", source: "https://github.com/ggml-org/whisper.cpp", note: "Speech recognition. The license text is with the `whisper-rs-sys` crate below.", files: [] },
  { name: "kaldi-native-fbank", on: "macOS and Windows", license: "Apache-2.0", source: "https://github.com/csukuangfj/kaldi-native-fbank", note: "Audio features for speaker separation. The license text is with the `knf-rs-sys` crate below.", files: [] },
  { name: "SQLite", on: "macOS and Windows", license: "Unlicense", source: "https://sqlite.org/copyright.html", note: "SQLite is in the public domain. It comes with the `libsqlite3-sys` crate.", files: [] },
  { name: "ONNX Runtime 1.22.0", on: "macOS and Windows", license: "MIT", source: "https://github.com/microsoft/onnxruntime", note: "Runs the speaker models. The second file has the notices of the code inside it.", files: ["onnxruntime-LICENSE.txt", "onnxruntime-ThirdPartyNotices.txt"] },
  { name: "Rust standard library", on: "macOS and Windows", license: "MIT OR Apache-2.0", source: "https://github.com/rust-lang/rust", files: ["rust-LICENSE-MIT.txt"] },
  { name: "Microsoft WebView2 loader", on: "Windows", license: "BSD-3-Clause", source: "https://www.nuget.org/packages/Microsoft.Web.WebView2", files: ["webview2-loader-LICENSE.txt"] },
  { name: "Vulkan loader (vulkan-1.dll)", on: "Windows", license: "Apache-2.0", source: "https://github.com/KhronosGroup/Vulkan-Loader", files: ["vulkan-loader-LICENSE.txt"] },
  { name: "NSIS (the Windows setup program)", on: "Windows", license: "Zlib", source: "https://nsis.sourceforge.io/License", note: "The setup program is made with NSIS. Its compression modules have their own terms, in the same file.", files: ["nsis-COPYING.txt"] },
  { name: "DirectML (DirectML.dll)", on: "Windows", terms: "Microsoft Software License Terms", source: "https://www.nuget.org/packages/Microsoft.AI.DirectML", note: "ONNX Runtime needs this file. Microsoft lets an application on Windows ship it.", files: ["directml-LICENSE.txt", "directml-ThirdPartyNotices.txt"] },
  { name: "Microsoft Visual C++ runtime (msvcp140.dll, msvcp140_1.dll, vcruntime140.dll, vcruntime140_1.dll, vcomp140.dll)", on: "Windows", terms: "Microsoft Visual Studio license terms", source: "https://learn.microsoft.com/en-us/cpp/windows/redistributing-visual-cpp-files", note: "Microsoft lets an application ship these files beside it.", files: [] },
];

/** Margin downloads these at setup. They are not in the app. Checked at the source on
 * 2026-12-24, and the two community-1 files on 2026-12-27 (D149). A computer that had Margin
 * before 0.0.16 can still have the last two. */
const MODELS = [
  { name: "Whisper (ggml-base.bin, ggml-small.bin, ggml-large-v3-turbo.bin)", license: "MIT", by: "OpenAI. The ggml files are from the whisper.cpp authors.", links: ["https://huggingface.co/ggerganov/whisper.cpp", "https://github.com/openai/whisper/blob/main/LICENSE"] },
  { name: "TheWhisper large-v3-turbo (ggml-large-v3-turbo-hindi.bin)", license: "CC-BY-4.0", by: "TheStage AI, from Whisper by OpenAI. Changed: converted to the ggml format and quantized to 8 bits (cstr on Hugging Face). The file is a copy on the releases page of Margin.", links: ["https://huggingface.co/TheStageAI/thewhisper-large-v3-turbo", "https://huggingface.co/cstr/thewhisper-large-v3-turbo-GGML", "https://creativecommons.org/licenses/by/4.0/"] },
  { name: "Silero voice activity detector (ggml-silero-v6.2.0.bin)", license: "MIT", by: "Silero Team", links: ["https://huggingface.co/ggml-org/whisper-vad", "https://github.com/snakers4/silero-vad"] },
  { name: "pyannote speaker-diarization-community-1, segmentation (segmentation-community-1.onnx)", license: "CC-BY-4.0", by: "pyannote. Changed: converted to the ONNX format (altunenes on Hugging Face).", links: ["https://huggingface.co/pyannote/speaker-diarization-community-1", "https://huggingface.co/altunenes/speaker-diarization-community-1-onnx", "https://creativecommons.org/licenses/by/4.0/"] },
  { name: "WeSpeaker ResNet34-LM speaker embedding, VoxCeleb (embedding-community-1.onnx)", license: "CC-BY-4.0", by: "WeSpeaker authors, from speaker-diarization-community-1 by pyannote. Changed: converted to the ONNX format (altunenes on Hugging Face).", links: ["https://huggingface.co/pyannote/wespeaker-voxceleb-resnet34-LM", "https://github.com/wenet-e2e/wespeaker/blob/master/docs/pretrained.md", "https://huggingface.co/altunenes/speaker-diarization-community-1-onnx", "https://creativecommons.org/licenses/by/4.0/"] },
  { name: "pyannote segmentation 3.0 (segmentation-3.0.onnx), until Margin 0.0.15", license: "MIT", by: "pyannote. The ONNX file is from the pyannote-rs release.", links: ["https://huggingface.co/pyannote/segmentation-3.0", "https://github.com/thewh1teagle/pyannote-rs/releases/tag/v0.1.0"] },
  { name: "WeSpeaker CAM++ speaker embedding, VoxCeleb (wespeaker_en_voxceleb_CAM++.onnx), until Margin 0.0.15", license: "CC-BY-4.0", by: "WeSpeaker authors. A model trained on VoxCeleb has the license of that data.", links: ["https://github.com/wenet-e2e/wespeaker/blob/master/docs/pretrained.md", "https://creativecommons.org/licenses/by/4.0/", "https://github.com/thewh1teagle/pyannote-rs/releases/tag/v0.1.0"] },
];

const problems = [];
const read = (file) => fs.readFileSync(file, "utf8").replace(/^\uFEFF/, "").replace(/\r\n/g, "\n").trimEnd();

/** The licenses that Margin takes from an SPDX expression, or null when no choice is
 * allowed. "/" is the old way to write OR. */
function choose(expression, allowed = ALLOWED) {
  const tokens = expression.replaceAll("/", " OR ").match(/\(|\)|[^\s()]+/g) ?? [];
  let at = 0;
  const atom = () => {
    if (tokens[at] === "(") {
      at++;
      const inner = either();
      at++;
      return inner;
    }
    const id = tokens[at++];
    let ok = allowed.includes(id);
    if (tokens[at] === "WITH") {
      at++;
      ok = ok && EXCEPTIONS.includes(tokens[at++]);
    }
    return ok ? [id] : null;
  };
  const both = () => {
    let out = atom();
    while (tokens[at] === "AND") {
      at++;
      const next = atom();
      out = out && next ? [...out, ...next] : null;
    }
    return out;
  };
  const either = () => {
    const choices = [both()];
    while (tokens[at] === "OR") {
      at++;
      choices.push(both());
    }
    const rank = (c) => Math.max(...c.map((id) => allowed.indexOf(id)));
    return choices.filter(Boolean).sort((a, b) => rank(a) - rank(b))[0] ?? null;
  };
  return either();
}

const NOTICE_FILE = /^(licen[sc]e|copying|copyright|notice|unlicense)/i;

/** The license files of a package, also those of code that it carries inside. */
function licenseFiles(dir) {
  const found = [];
  const walk = (at, depth) => {
    for (const entry of fs.readdirSync(at, { withFileTypes: true })) {
      const full = path.join(at, entry.name);
      if (entry.isDirectory()) {
        if (depth < 4 && !["target", "node_modules", "tests", "test", "examples", "benches"].includes(entry.name)) walk(full, depth + 1);
      } else if (NOTICE_FILE.test(entry.name) && !/\.(rs|c|h|cpp|py|js|ts)$/i.test(entry.name)) {
        found.push(full);
      }
    }
  };
  walk(dir, 0);
  return found.sort();
}

function rustPackages() {
  const seen = new Map();
  for (const target of TARGETS) {
    const args = ["metadata", "--format-version", "1", "--locked", "--filter-platform", target.triple, "--manifest-path", path.join(root, "src-tauri/Cargo.toml"), ...target.features];
    const meta = JSON.parse(execFileSync("cargo", args, { maxBuffer: 1 << 28, stdio: ["ignore", "pipe", "inherit"] }));
    const packages = new Map(meta.packages.map((p) => [p.id, p]));
    const nodes = new Map(meta.resolve.nodes.map((n) => [n.id, n]));
    const done = new Set();
    const todo = [meta.resolve.root];
    while (todo.length) {
      const id = todo.pop();
      if (done.has(id)) continue;
      done.add(id);
      for (const dep of nodes.get(id).deps) {
        const macro = packages.get(dep.pkg).targets.some((t) => t.kind.includes("proc-macro"));
        if (!macro && dep.dep_kinds.some((k) => k.kind === null)) todo.push(dep.pkg);
      }
    }
    done.delete(meta.resolve.root);
    for (const id of done) {
      const p = packages.get(id);
      const key = `${p.name} ${p.version}`;
      if (!seen.has(key)) {
        const authors = p.authors.map((a) => a.replace(/\s*<[^>]*>/, "").trim()).filter(Boolean);
        seen.set(key, { name: p.name, version: p.version, license: p.license, dir: path.dirname(p.manifest_path), authors, source: p.repository ?? `https://crates.io/crates/${p.name}/${p.version}` });
      }
    }
  }
  return [...seen.values()];
}

function npmPackages() {
  const seen = new Map();
  const add = (name, from) => {
    let dir = from;
    while (!fs.existsSync(path.join(dir, "node_modules", name, "package.json"))) {
      const up = path.dirname(dir);
      if (up === dir) throw new Error(`${name} is not in node_modules. Run bun install.`);
      dir = up;
    }
    const at = path.join(dir, "node_modules", name);
    const p = JSON.parse(fs.readFileSync(path.join(at, "package.json"), "utf8"));
    const key = `${p.name} ${p.version}`;
    if (seen.has(key)) return;
    const author = typeof p.author === "string" ? p.author.replace(/\s*[<(][^>)]*[>)]/g, "") : p.author?.name;
    const source = (typeof p.repository === "string" ? p.repository : p.repository?.url) ?? `https://www.npmjs.com/package/${p.name}`;
    seen.set(key, { name: p.name, version: p.version, license: p.license, dir: at, authors: author ? [author] : [], source: source.replace(/^git\+/, "").replace(/\.git$/, "") });
    for (const dep of Object.keys(p.dependencies ?? {})) add(dep, at);
  };
  for (const name of Object.keys(JSON.parse(fs.readFileSync(path.join(root, "package.json"), "utf8")).dependencies)) add(name, root);
  return [...seen.values()];
}

// One text for all packages that have the same one.
const texts = new Map();
function keep(text, owner) {
  const hash = createHash("sha256").update(text.replace(/\s+/g, " ")).digest("hex");
  if (!texts.has(hash)) texts.set(hash, { text, owners: new Set() });
  texts.get(hash).owners.add(owner);
}

function section(packages) {
  const lines = ["| Package | Version | License | Source |", "|---|---|---|---|"];
  for (const p of packages.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : a.version < b.version ? -1 : 1))) {
    const chosen = p.license ? choose(p.license) : null;
    if (!chosen) {
      problems.push(`${p.name} ${p.version}: license "${p.license ?? "not given"}" is not on the list`);
      continue;
    }
    lines.push(`| ${p.name} | ${p.version} | ${p.license} | ${p.source} |`);
    const owner = `${p.name} ${p.version}`;
    const files = licenseFiles(p.dir);
    for (const file of files) keep(read(file), owner);
    // A package with no license file of its own (a file of code inside it does not count):
    // the standard text, and who wrote the package.
    if (!files.some((f) => path.dirname(f) === p.dir)) {
      for (const id of chosen) {
        const standard = path.join(root, "licenses/texts", `${id}.txt`);
        if (!fs.existsSync(standard)) {
          problems.push(`${owner} has no license file, and licenses/texts/${id}.txt is not there`);
          continue;
        }
        const by = p.authors.length ? p.authors.join(", ") : `the authors of ${p.name}`;
        keep(`${owner}\nCopyright (c) ${by}\nThe package has no license file. This is the standard text of ${id}.\n\n${read(standard)}`, owner);
      }
    }
  }
  return lines.join("\n");
}

/** A code block that a text cannot close early. */
function block(text) {
  const longest = Math.max(2, ...(text.match(/~+/g) ?? []).map((m) => m.length));
  const fence = "~".repeat(longest + 1);
  return `${fence}text\n${text}\n${fence}`;
}

function build() {
  const rust = section(rustPackages());
  const npm = section(npmPackages());
  const native = NATIVE.map((n) => {
    if (n.license && !choose(n.license)) problems.push(`${n.name}: license "${n.license}" is not on the list`);
    const head = [`### ${n.name}`, "", `- On: ${n.on}`, `- License: ${n.license ?? n.terms}`, `- Source: ${n.source}`];
    if (n.note) head.push(`- ${n.note}`);
    return [head.join("\n"), ...n.files.map((f) => block(read(path.join(root, "licenses/native", f))))].join("\n\n");
  });
  const models = MODELS.map((m) => {
    if (!choose(m.license, ALLOWED_MODELS)) problems.push(`${m.name}: license "${m.license}" is not on the list`);
    return [`### ${m.name}`, "", `- License: ${m.license}`, `- By: ${m.by}`, ...m.links.map((l) => `- ${l}`)].join("\n");
  });
  const shared = [...texts.values()]
    .map((t) => ({ owners: [...t.owners].sort(), text: t.text }))
    .sort((a, b) => (a.owners.join() + a.text < b.owners.join() + b.text ? -1 : 1))
    .map((t) => `Used by: ${t.owners.join(", ")}\n\n${block(t.text)}`);
  return [
    "# Third-party notices",
    "",
    "Margin is MIT licensed (LICENSE). It ships the work of other people. This file has their",
    "licenses, for macOS and Windows. `scripts/third-party-notices.mjs` writes it. Do not edit it.",
    "",
    "## Models that Margin downloads",
    "",
    "They are not in the app. Margin downloads them at setup.",
    "",
    models.join("\n\n"),
    "",
    "## Native code and runtimes",
    "",
    native.join("\n\n"),
    "",
    "## Rust crates",
    "",
    "Margin uses them as they are published, also the ones under MPL-2.0. The source of each is at its link.",
    "",
    rust,
    "",
    "## JavaScript packages and fonts",
    "",
    "The font Recursive is in the package `@fontsource-variable/recursive`, under the SIL Open Font License.",
    "",
    npm,
    "",
    "## License texts of the crates and packages",
    "",
    shared.join("\n\n"),
    "",
  ].join("\n");
}

const notices = build();
if (problems.length) {
  console.error(`third-party notices:\n  ${problems.join("\n  ")}`);
  process.exit(1);
}
if (process.argv.includes("--check")) {
  if (!fs.existsSync(OUT) || fs.readFileSync(OUT, "utf8").replace(/\r\n/g, "\n") !== notices) {
    console.error("THIRD-PARTY-NOTICES.md is out of date. Run: bun scripts/third-party-notices.mjs");
    process.exit(1);
  }
  console.log("third-party notices: up to date, every license is on the list");
} else {
  fs.writeFileSync(OUT, notices);
  console.log(`wrote ${path.relative(root, OUT)} (${Math.round(notices.length / 1024)} KB, ${texts.size} license texts)`);
}
