# Open risks

This page lists every open risk, known cost and open measurement from
[DECISIONS.md](../DECISIONS.md) in one table. Each row gives the decision, the risk in one
sentence, and its state today. Read the page before you trust a measured claim in a
decision.

A new decision that has an open risk adds a row here. When a measurement settles a row,
change its state and name the date and the source. Do not delete the row.

Decisions D67 to D94 are reserved for an open pull request. They are not in
DECISIONS.md, so they are not in this table.

The state column uses only what the decisions, the issue texts and the field logs say.
"Open" means that no later fact in the repository settles the line.

## Rolling transcription and the wait after Stop

| Decision | Risk or open measurement | State today |
|---|---|---|
| D47 | Not measured: GPU, battery and heat during a real call, with the live transcript running at the same time. | Partly measured on a replay in D52. Real calls (Margin 0.0.11, 19 to 29 November 2026) show the cost: one second of stem audio took 0.54 to 0.93 s of compute, and one Whisper call grew from about 3 s to 6 to 12 s. Not measured as battery or heat on a real call. D95 keeps the thread going for the whole meeting, so the heat and battery cost of a thread that is always behind is the same open measurement. |
| D47 | The thread stops for the rest of the meeting when it is 8 minutes behind, to protect the capture. | Replaced by D95. The fact behind it was wrong: the thread only reads the capture files, so a thread that is behind does not put the capture at more risk. Rolling stopped in 7 of 9 calls of 30 minutes or more (issue #27). The thread now keeps going, and stops only for a real failure. |
| D49 | If core changes its chunker, Margin's copy cuts in the wrong place. A test guards this. | Replaced by D102. Core v0.34 accepts a piece only at decode-group cuts. Margin now asks core's `DecodePlan` for the cuts and has no copy of the chunker. Tests run core's `matches_span` on Margin's pieces. |
| D49 | Two cuts are not reset points of the chunker. The quietest-100 ms fallback can move the chunks near it. | Changed by D102. The cut of D49 is gone. A full window with no cut at all still gives a quiet-window piece, which core rejects (see the D102 rows below). |
| D49 | Margin keeps its own copy of the chunker rules until core makes a cut helper public (UPSTREAM-PATCHES.md #16). | Partly settled by D102. Margin uses core's public `DecodePlan` and has no chunker copy. It still copies the group target, because `meeting_group_target` is `pub(crate)`. A test reads core's source. |
| D52 | "Turbo keeps up": 298 s of compute for 660 s with Best. | Measured wrong in daily use. D95 builds on this and no longer needs it to be true. The number came from 11 minutes of one call, replayed, on a debug build, with the Whisper `small` live transcript. D56 then changed the live transcript to Apple Speech. No one measured again. Rolling gave up in 7 of 9 real calls of 30 minutes or more, and the wait after Stop was 13 to 104 minutes in those seven. |
| D52 | Not measured: the `base` live model on the Hindi and English call. | Open. |
| D52 | A slower Mac than the M4 can fall behind. | It happened on the M4 (MacBook Air, 16 GB) itself, and rolling stopped itself then. Since D95 the thread no longer stops for being behind, so a slower Mac leaves more work for the wait after Stop. Not measured on a real call. An idle M4 on AC power needs 442 s of compute for the first 480 s of one call (ratio 0.92). |
| D60 | Not measured on a real call: the redo of rolling pieces when the settings change. | Open. A title no longer makes pieces stale (D96). The log line "rolling transcription finished" counts `redone`. The field log of 25 November still has 28 "different transcription settings" rejections, and D96 explains them. Core v0.34 words this reason "different transcription settings or decode hints (title/context/calendar/vocabulary)". |
| D60 | A title typed in the last minute before Stop can still leave pieces that do not match. | Code changed in D96 for a title: it no longer makes pieces stale. A Settings change or a vocabulary change in the last minute can still leave pieces that do not match. The thread watches both files and does the pieces again only when it has time. Stop waits for at most one piece (20 s). |
| D95 | Not measured: the effect of rolling that never stops on the wait after Stop, in a real call. | Code changed in D95 and tested with injected audio. Not measured on a real call yet. Measure on battery, with the Apple Speech live transcript on, and write the numbers into D95. |
| D95 | Not measured: a lighter model for rolling, with Best for the final pass. | Open. Not done. Core takes a piece only when its settings match the final pass, and the model is one of the settings. So the pieces of a lighter model would need a core change. |
| D95 | The window does not show the rolling progress (`behind_secs`, `recorded_secs`, `stopped`). | Code changed on this branch: the live view and the chip tooltip say when the thread is behind or stopped (`facts.ts`). Not seen on a real call. D95 itself still says that the window does not show it, so the text of D95 is old on this point. |
| D96 | A title typed after the first piece started does not name the file. The file name comes from the title at that moment, or from core's fallback when there was none. The later title is only in the frontmatter. | Open. Known cost. A rename of the file needs a core call that can race with processing. |
| D96 | A title that is cleared after the first piece started does not clear the meeting's title. | Open. Known cost. |
| D96 | The final pass hints have no words of a title that is typed later. | Measured as small in one 8-minute test (826 against 823 words). Not measured on a longer call. |
| D97 | After Stop, nothing told macOS that the worker is busy (issue #28). A closed lid or an idle Mac sleeps, and the worker stops with it. | Measured with `pmset -g log` on Margin 0.0.11. Asleep during a job: 25 min of 69, 4 min of 57, and 63 min of 106. The power log starts on 23 November, so earlier jobs cannot be checked. Windows has the same gap. See the issue "Sleep". Code changed in D97: the worker holds an assertion, so idle sleep stops. Not tested: a real worker on a real job, and a real sleep. The processing view now says that Margin keeps the Mac awake. |
| D55 | The cause of the worker stop 10 s after a Quit is not known. | Open. D100 adds an end line to the worker's log ("processing worker finished") and a panic hook, so a later case shows whether the worker ended on its own. Not tried on a real Quit. D55 asks core to resume a retry. The minutes-core pull request 1346 does this in v0.34, and Margin pins v0.34.2 since D102. Not tested in Margin. |
| D97 | A closed lid, the Apple menu, a low battery and a thermal emergency still sleep the Mac, with the assertion held. | Known cost. Apple's header and QA1340 say so. The processing view says "Margin keeps your Mac awake until this is done. Closing the lid pauses it." It gives no estimate of the wait (issue #28 asked for one). Not seen on a real job. |
| D97 | Not known: that the OS drops the assertion or the execution state when the process crashes or is killed. | One observation on macOS: after `kill -9` of a test process, `pmset -g assertions` did not list it. No document found. Windows: not tested. |
| D97 | The Windows code (`SetThreadExecutionState`) is not compiled or run. | Open. Needs a Windows build and `powercfg /requests`. |
| D97 | Not measured: the effect of the assertion on battery use and heat during a long job. | Open. |
| D98 | Seconds asleep come from a gap between two clocks, checked every 5 s. A wall clock that is set forward counts as sleep. A gap under 2 s is ignored. | Open. Not compared with `pmset -g log` on a real sleep. |
| D98 | Windows records no seconds asleep (`null`), and no power source or thermal state. | Open. Rust's `Instant` counts sleep there, so the same method does not work. |
| D98 | The facts keep the engine that the config asks for, not the engine that core used. | Open. Core's `effective_batch_engine` is not public in the pin. |
| D98 | Not run: the worker on a real job (the stage times, the sleep watch and the two core events were tested with injected clocks and a local subscriber only). | Open. The processing view, the meeting's Details and "Copy diagnostics" read these facts. They were not seen with facts of a real job. |
| D98 | The facts files are never pruned. Reset removes them. | Known cost. They are small and hold no title. |
| D102 | The model stays in memory for the whole meeting after the first piece starts (about 1.6 GB for large-v3-turbo). Before, it was in memory only while a piece ran. | Open. Not measured. |
| D102 | On a sparse stem, one piece can be up to 600 s. A full window with no cut gives a piece that core rejects, and core transcribes that range after Stop. | Open. Known cost. Tests cover a sparse synthetic stem. Not seen on a real call. |
| D102 | The job's checkpoint file (`<jobs>/<id>.checkpoint.json`, with transcript lines) stays on disk after a Failed or NeedsReview job, until the job's audio is removed. Margin has no step that removes it. | Open. From upstream (v0.34.0). Not tested in Margin. |
| D102 | Not measured on v0.34.2: the speed and the wait after Stop on real Hindi and English audio. | Open. Measured on 2026-11-30 on a synthetic call of 8 minutes in Hindi and English (D102): core accepted 6 of 6 pieces, and the wait from Stop to the transcript was 25 s against 60 s for 0.0.11. Synthetic voices are clean speech. On 8 minutes of a real call, a reviewer measured v0.34.1: 91 chunks became 75 calls, and the timing was the same as the pin. |
| D102 | With decode groups, Whisper detects one language for each group. On audio that mixes Hindi and English sentences, more Hindi comes out as English text or in Latin letters. | Open. Measured on the synthetic call of D102: 19 lines with Devanagari text against 37 for 0.0.11. Not checked on a real call. |
| D102 | A meeting that used rolling pieces no longer has exactly the words of a normal run. | Open. The e2e pass measures 185 of 188 words the same on a synthetic call. At 209265f it was 69 of 69 on a shorter call. |
| D102 | Echo suppression is on by default in core (`transcription.cross_source_echo_suppression`). Not tested on a real call without headphones. | Open. From upstream (v0.33.2). Margin does not set the key. |
| D105 | Not tested with a real calendar or a signed build. The time after Stop on real meetings is not measured. | Open. Tested with a fake calendar and synthetic speech on 2026-12-24. |
| D105 | An event or an attendee that is added after the first piece is not in the meeting. | Open. Known cost. |

## Live checks while recording, and the logs

| Decision | Risk or open measurement | State today |
|---|---|---|
| D99 | Not run on a real call: the alert for a silent other side, and the alert for files that do not grow. The tests use a fake clock, injected file sizes and injected levels. | Open. |
| D99 | The level of a stem file may not match the level that core's helper reports. The scale is the same on paper (`min(100, rms * 2000)`), and nobody compared the two on one call. | Open. |
| D99 | A false alarm: the other people are muted while you present, or you wait alone in a call. The text says "if they are speaking". | Known cost. |
| D99 | The check shows a stall. It does not repair it. Core's mixer pairs the sources by chunk count (REC-4), and the late source can stay out of step after a stall. | Open. It needs a patch in core. |
| D99 | Not seen on screen: the notification for a recording that ended by itself, and the window that comes forward. | Open. The code is in `recorder.rs`, and a test covers the text of the notification. |
| D99 | The notice on a meeting covers the kinds and codes that core's source has at the pinned tag. A new code gives no notice. | Known cost. |
| D100 | Not seen in the app: a click on the failure notification (`open-job`), and Dismiss on a failed job. | Open. The code is in `processing.rs`, `notify.rs` and `App.tsx`. |
| D100 | Not tried: a worker that panics or is killed, to see the end line and the panic line in `margin.log`. | Open. A test covers the panic hook. |
| D100 | Not tried: the rotation of `margin.log` with a real 5 MB file, and a worker that runs during the rotation. | Open. The rotation has a test on a temporary folder. |
| D100 | The two INFO lines for each Whisper chunk stay in `margin.log`. Core writes them, and no filter hides only these. | Known cost. |
| D100 | `events.jsonl`, `live-transcript.jsonl` and the job archive still hold titles and notes (DATA-7). | Open. Not part of this change. |

## minutes-core

| Decision | Risk or open measurement | State today |
|---|---|---|
| D46 | One patch in a fork, rebased for each core release. | Replaced by D48. Core merged the patch as PR #1316, and Margin pins upstream by commit. |
| D48 | The pin is a commit of upstream `main`, not a tag. | Settled. The pin is the tag v0.34.2 since D102. The pin moves only with `scripts/bump-upstream.sh`. The steps are in [development.md](development.md). |
| D54 | Not measured on Margin's audio: `name_correction`, `diarization.model = "community-1"` and `diarization.embedding_model = "cam++-lm"`. | Open. |
| D56 | Margin keeps a Swift helper until core allows Apple Speech during a recording. | Open. The helper builds with Xcode 26 or later. |
| D64 | The workflow token opens the pull request, so `ci.yml` waits for a person to approve it. | Open. A GitHub App token would need a new secret, so it is left to the owner. |
| D64 | Not known: the end-to-end pass works on a GitHub runner (speech models, macOS voices). | Known now: the e2e setup failed on pull request #24. Not recorded in D64. |

## The recording chip, the window and onboarding

| Decision | Risk or open measurement | State today |
|---|---|---|
| D35 | No microphone level meter in onboarding. "Add later." | Open. The meter shows only after `microphone == granted`. |
| D53 | The chip does not show over a full-screen app. D53 says "This needs a decision." | Open. The code still uses `FullScreenAuxiliary` only. |
| D53 | Not checked: VoiceOver, reduced motion, a second display and a real call app. | Open. |
| D54 | Screen-share hiding: not checked for the recording chip, macOS 14 and 15, and a real call app. | Open. |

## Added recordings

| Decision | Risk or open measurement | State today |
|---|---|---|
| D108 | The Opus decoder (`ropus`) is young and has one author. | Open. Its version is in the lock. The tests compare the sound, and damaged packets did not stop it. |
| D108 | A voice note was not tried from a real messaging app. | Open. The test files come from libopus and from macOS. |
| D108 | Compressed files were not run on Windows, where Symphonia decodes them. Upstream issue 21 says that its AAC decoder can make Whisper repeat text on non-English audio. | Open. macOS uses Apple's decoder. |
| D108 | Speaker separation gave one speaker for a 36 s talk of two made voices after AAC, and two for the WAV. | Open. Core's clustering, one sample. A 4 min AAC file gave two. |
| D115 | DirectML's license says that the software can collect data for Microsoft. | Open. Not measured. Windows only. |
| D108 | Not tested: a real iPhone and Android phone, a cloud folder with files that are not downloaded, and the drop in the real window. | Open. |
| D108 | A phone file that was only in the cloud when the folder was turned on, and that got a new time later, is named in Settings and not added. | Known cost. Margin cannot compare it without a download. |
| D108 | A cloud service that never ends a download holds the add of that file, and every add and Reset after it. | Open. Only a read in its own thread could have a time limit. |
| D108 | A voice note in Opus that lost more than 60 s in one place is added with no message, and the later words have earlier times. | Open. Every sound that is there is kept. |
| D108 | The decoders were tried with made-up damage in m4a, raw AAC, WAV, mp3 and Ogg Opus. A damaged Vorbis file was not tried. | Open. |
| D108 | The audio of a renamed or moved meeting, and of the time before a Reset, stays for ever, whatever *Keep audio* says. | Known cost. No record says whose file it is. |
| D108 | An m4a in parts that has no length in its header can lose sound with no message. | Open. The length of each part would need a read of every part. |
| D108 | Core can still write over a sound file that appears between the last stage of a job and its end. | Open. It is a moment of less than a second. UPSTREAM-PATCHES.md #27 closes it. |
| D108 | Two people in a recording under 3 minutes become a Note. | Known cost. *Turn into a meeting* makes the meeting. |

## Windows

| Decision | Risk or open measurement | State today |
|---|---|---|
| D61 | Not known: how Windows records the other people on a call. Core's `core-audio-tap` backend is for macOS only. | Open. It needs its own decision. Upstream issue 253 is the open request. |
| D62 | Not tested: a real microphone, a release build, a PC that never had the build tools, Ask, summaries and the tray. | Partly settled. D63 records that a real microphone works. D62 has no note that says so. The rest is open. |
| D63 | Not known: if an update from the Store resets the microphone answer. | Open. |
| D63 | Not measured: a mostly Hindi meeting, the live transcript on the GPU, a second PC, and a PC with no `vulkan-1.dll`. | Open. |
| D65 | The installer has no code signing certificate, and SmartScreen warns. | Open. A certificate is a later decision. |
| D66 | Not tested: an update from GitHub over HTTPS, and the Windows jobs on a runner. | Open. |
| D66 | A release with no Windows entry in `latest.json` shows an error in Settings → Updates on Windows. | Known cost. Check the draft before you publish. |

## The logo

| Decision | Risk or open measurement | State today |
|---|---|---|
| D103 | Not tested: the red dot of a recording in the real menu bar, and the tray icons for each display scale on a Windows PC. | Open. |
| D106 | Not measured: the number of names per call on the 31 real calls, and how many voices core finds at the microphone in a room that was recorded as a call. With one voice, the whole room shows as "Speaker 1". | Open. Not measured. |
| D109 | Not measured: which cause leaves the player with no length, audio that is still loading or a WAV header with size 0. The length now comes from the meeting file. | Open. If Play fails too, the WAV header is the cause. |
| D112 | A confirm of a wrong name in a rename saves a voice sample under that name when *Recognize this voice* is on. A second rename does not remove it. | Known cost. Settings can forget the voice. |
| D112 | A very small voice keeps its place in the colour order when its lines show as *Them*. A colour can be skipped, and two people six places apart share a colour. | Known cost. The name is always there. |
