<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/app-icon-dark.png">
    <img src="docs/images/app-icon-light.png" width="128" alt="The Margin app icon">
  </picture>
</p>

<h1 align="center">Margin</h1>

<p align="center">A calm meeting notepad for Mac and Windows. You write the notes. Margin records the call, writes the transcript and saves each meeting as Markdown on your computer.</p>

<p align="center"><a href="https://margin.akashmishra.com">margin.akashmishra.com</a></p>

<p align="center">
  <a href="https://github.com/askysh/margin/releases/latest"><img src="https://img.shields.io/github/v/release/askysh/margin" alt="Latest release"></a>
  <a href="https://github.com/askysh/margin/actions/workflows/ci.yml"><img src="https://github.com/askysh/margin/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <img src="https://img.shields.io/badge/macOS-14.4%2B%20Apple%20Silicon-lightgrey" alt="macOS 14.4 or later, Apple Silicon">
  <img src="https://img.shields.io/badge/Windows-11-lightgrey" alt="Windows 11">
  <a href="LICENSE"><img src="https://img.shields.io/github/license/askysh/margin" alt="License: MIT"></a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/screenshot-dark.png">
    <img src="docs/images/screenshot-light.png" width="820" alt="A meeting in Margin: your notes on the left, the transcript with speaker names on the right">
  </picture>
</p>

## Why Margin

- **The notepad comes first.** You type notes in your own words while Margin records the
  call. The live transcript stays beside your notes, not in their place.
- **Everything runs on your computer.** Transcription, speaker separation and voice
  recognition are local. Summaries and Ask are optional, and off until you choose an engine.
- **Your meetings are plain Markdown.** Each meeting is a `.md` file in a folder you choose.
  Obsidian and any text editor can read it.
- **Work and private stay apart.** Each folder has its own Claude account, or none.

[The guide](docs/guide.md) says what each part does and what Margin cannot do yet.

## Install

**Mac**, with Apple Silicon and macOS 14.4 or later:

```bash
brew install --cask askysh/tap/margin
```

Or download the `.dmg` from the
[latest release](https://github.com/askysh/margin/releases/latest). Apple notarized the app.

**Windows 11**, 64-bit: download `MarginNotes-setup` from the
[latest release](https://github.com/askysh/margin/releases/latest). The app is called
*Margin Notes* there. The installer has no signing certificate yet, so Windows shows a
warning. Choose *More info*, then *Run anyway*. The release has the checksums.

Margin updates itself, and never during a recording. Settings → About and updates turns
the automatic check off.

## Privacy

The app has no account and no analytics. Audio, transcripts and notes stay on your computer,
unless one of these applies:

- You choose an engine for **Summaries**, or use **Ask**. Claude then gets the text, under
  your own account. Ollama keeps it on your computer.
- You **connect a Claude app** to a folder. The app reads that folder only.
- Your meetings folder is in a **synced folder**, such as iCloud Drive or OneDrive.

Margin downloads its speech models from Hugging Face and GitHub, and checks GitHub for a new
version. When you add a **calendar**, Margin asks its provider directly.
The website counts visits, without cookies. [PRIVACY.md](PRIVACY.md) is the full policy.

Tell people when you record them. In many places the law requires it.

## Development

Margin is Tauri v2 with a React UI in `src/` and Rust in `src-tauri/`. The engine is
[minutes-core](https://github.com/silverstein/minutes), which supplies the recording, the
transcription, the speaker separation and the Markdown output.

- [docs/development.md](docs/development.md): build, run and test.
- [docs/README.md](docs/README.md): a map of the other docs.
- [DECISIONS.md](DECISIONS.md): each product and technical decision, with its reason.

## Contributing

Issues and pull requests are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) first.

For a bug, choose *Report a problem* in Settings → About, or in the *More* menu of the meeting. It makes
a text with the facts that we need. Send it by email, as a GitHub issue or as a file. It has no titles, no names, no
dates and no file names.

The log file `margin.log` can help too. It is in
`~/Library/Application Support/Margin/state/logs/` on a Mac and in
`%LOCALAPPDATA%\Margin\state\logs\` on Windows. It holds file names, and a file name holds the meeting title. Read it
before you attach it.

## Security

Report a vulnerability privately through
[GitHub security advisories](https://github.com/askysh/margin/security/advisories/new).
[SECURITY.md](SECURITY.md) says what counts.

## License

MIT, see [LICENSE](LICENSE). minutes-core is MIT licensed by its authors.
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) has the licenses of the other software in
the app.
