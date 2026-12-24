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
| D97 | The Windows code (`SetThreadExecutionState`) is not checked with `powercfg /requests`. | Open. It compiles, and its unit test passes on Windows (2026-12-24). |
| D97 | Not measured: the effect of the assertion on battery use and heat during a long job. | Open. |
| D98 | Seconds asleep come from a gap between two clocks, checked every 5 s. A wall clock that is set forward counts as sleep. A gap under 2 s is ignored. | Open. Not compared with `pmset -g log` on a real sleep. |
| D98 | Windows records no seconds asleep (`null`), and no power source or thermal state. | Open. Rust's `Instant` counts sleep there, so the same method does not work. |
| D98 | The facts keep the engine that the config asks for, not the engine that core used. | Open. Core's `effective_batch_engine` is not public in the pin. |
| D98 | Not run: the worker on a real job (the stage times, the sleep watch and the two core events were tested with injected clocks and a local subscriber only). | Open. The processing view, the meeting's Details and "Copy diagnostics" read these facts. They were not seen with facts of a real job. |
| D98 | The facts files are never pruned. Reset removes them. | Known cost. They are small and hold no title. |
| D102 | The model stays in memory for the whole meeting after the first piece starts (about 1.6 GB for large-v3-turbo). Before, it was in memory only while a piece ran. | Measured on 2026-12-24 (D114): the app holds about 0.6 GB with the small live model, and about 1.7 to 2.3 GB once the large model loads. Since D114 it gives the model up when the worker wants it. It still keeps the model while a recording runs. |
| D102 | On a sparse stem, one piece can be up to 600 s. A full window with no cut gives a piece that core rejects, and core transcribes that range after Stop. | Open. Known cost. Tests cover a sparse synthetic stem. Not seen on a real call. |
| D102 | The job's checkpoint file (`<jobs>/<id>.checkpoint.json`, with transcript lines) stays on disk after a Failed or NeedsReview job, until the job's audio is removed. Margin has no step that removes it. | Open. From upstream (v0.34.0). Not tested in Margin. |
| D102 | Not measured on v0.34.2: the speed and the wait after Stop on real Hindi and English audio. | Open. Measured on 2026-11-30 on a synthetic call of 8 minutes in Hindi and English (D102): core accepted 6 of 6 pieces, and the wait from Stop to the transcript was 25 s against 60 s for 0.0.11. Synthetic voices are clean speech. On 8 minutes of a real call, a reviewer measured v0.34.1: 91 chunks became 75 calls, and the timing was the same as the pin. |
| D102 | With decode groups, Whisper detects one language for each group. On audio that mixes Hindi and English sentences, more Hindi comes out as English text or in Latin letters. | Open. Measured on the synthetic call of D102: 19 lines with Devanagari text against 37 for 0.0.11. Not checked on a real call. |
| D102 | A meeting that used rolling pieces no longer has exactly the words of a normal run. | Open. The e2e pass measures 185 of 188 words the same on a synthetic call. At 209265f it was 69 of 69 on a shorter call. |
| D102 | Echo suppression is on by default in core (`transcription.cross_source_echo_suppression`). Not tested on a real call without headphones. | Open. From upstream (v0.33.2). Margin does not set the key. |
| D105 | Not tested with a real calendar or a signed build. The time after Stop on real meetings is not measured. | Open. Tested with a fake calendar and synthetic speech on 2026-12-24. |
| D105 | An event or an attendee that is added after the first piece is not in the meeting. | Open. Known cost. |
| D114 | Peak memory and the wait were measured with synthetic speech, a simulated capture and the headless developer bridge (no window). Not measured on a real call, on battery or with a signed build. | Open. Measured on 2026-12-24 on a MacBook Air M4 (D114). |
| D114 | A new recording gets no rolling pieces while the worker transcribes the last meeting. After a long meeting, the new one falls behind, and more audio is left at its Stop. | Open. Known cost. |
| D114 | Two copies can still load: a `margin --dev` command that transcribes in its own process, the Minutes app or CLI (they do not take Margin's lock), a lock file that cannot be opened, or an app that hangs with the model for 25 minutes (the worker then goes on), and a worker of an older version that still runs after an update. | Open. Known. |
| D114 | A piece that runs longer than 20 s at Stop is not waited for. The worker does its audio again after it gets the lock. | Open. Not seen: a piece is now one decode group. |
| D114 | The model lock is not compiled or run on Windows. | Open. |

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

## Windows

| Decision | Risk or open measurement | State today |
|---|---|---|
| D61 | Not known: how Windows records the other people on a call. Core's `core-audio-tap` backend is for macOS only. | Settled by D104: WASAPI loopback. |
| D62 | Not tested: a real microphone, a release build, a PC that never had the build tools, Ask, summaries and the tray. | Partly settled. D63 records that a real microphone works. D62 has no note that says so. The rest is open. |
| D63 | Not known: if an update from the Store resets the microphone answer. | Open. |
| D63 | Not measured: a mostly Hindi meeting, the live transcript on the GPU, a second PC, and a PC with no `vulkan-1.dll`. | Open. |
| D65 | The installer has no code signing certificate, and SmartScreen warns. | Open. A certificate is a later decision. |
| D66 | Not tested: an update from GitHub over HTTPS, and the Windows jobs on a runner. | Open. |
| D66 | A release with no Windows entry in `latest.json` shows an error in Settings → Updates on Windows. | Known cost. Check the draft before you publish. |
| D104 | minutes-core is pinned to a commit of `askysh/minutes`. A bump to an upstream ref without the two changes takes them away. | Open until upstream has both. Check each bump. |
| D104 | A call recording has all the sound of the PC, not only the call. | Known cost. |
| D104 | Windows does not suggest recording when a call starts. | Settled by D119 (2026-12-25). Not tried with a real call program, see D119. |
| D104 | The end-to-end pass on Windows does not check that a saved voice gets its name in the next meeting. Core's speaker model does not tell the two Windows voices apart. | Open. Check it with two real people. |
| D104 | Not measured: a real call in Teams, Zoom or a browser, and the You / Them guess on real speech. | Open. |
| D119 | Not tested: a real sign-in starts Margin with no window, for the installer and for the Store package. The `Run` value, the startup task and `--at-login` were tried each on its own (2026-12-25). | Open. |
| D119 | Margin reads *turned off in Task Manager* from `StartupApproved`, which Microsoft does not document. | Known cost. If Windows changes it, the switch of the installer build shows on. |
| D119 | Not measured: the call suggestion with a real call in Teams, Zoom, FaceTime, another call program or a browser, on either system. Windows was tried with a test program that opens the microphone. macOS was tried with a fake list and one read with no program in a call. | Open. |
| D119 | Some bundle ids of call programs and browsers are from memory and public reports, not from a Mac that has them: Zoom, Teams, Webex, Discord, Signal, Telegram, Skype, RingCentral, GoTo and most browsers. | Open. `margin --dev calls --all` during a call shows the real id. |
| D119 | macOS names the program of a helper such as Safari's with a function that is not public. A macOS update can change it. | Known cost. Without it, a WebKit process counts as a browser. |
| D119 | Not tested: that FaceTime records in `avconferenced`, and that the process list of Core Audio follows a microphone that a program opens and closes. | Open. A real call shows both. |
| D119 | A call program that keeps the microphone open with no call asks as if a call started. A program that closes the microphone for 2 minutes with no recording asks again. A new call in the same program within 2 minutes gets no question. | Known cost. Open until it is seen with real programs. |
| D119 | A browser tab or a call window that holds the microphone after a call keeps a silent call recording for about an hour more than the chosen limit. In a room with noise, only core's 8 hours end a recording. | Known cost. |
| D119 | Windows can keep the notification back, for example with *Do not disturb*. With the window hidden, nothing else asks. | Known cost. In the test of 2026-12-25 no banner showed on screen, and the cause was not checked. |
| D119 | Not tried: the chip on a second monitor, at another scale, with virtual desktops, with Narrator and over a real call program. | Open. A unit test covers the place at 150 %. |
| D119 | A program that takes the screen in exclusive mode can cover the chip. | Known cost. Not tried. |
| D119 | The chip takes no keyboard, so Tab, the arrow keys and Escape do not reach it. | Known cost. Ctrl+Alt+Shift+R stops the recording. |

## The logo

| Decision | Risk or open measurement | State today |
|---|---|---|
| D103 | Not tested: the red dot of a recording in the real menu bar, and the tray icons for each display scale on a Windows PC. | Open. |
| D106 | Not measured: the number of names per call on the 31 real calls, and how many voices core finds at the microphone in a room that was recorded as a call. With one voice, the whole room shows as "Speaker 1". | Open. Not measured. |
| D109 | Not measured: which cause leaves the player with no length, audio that is still loading or a WAV header with size 0. The length now comes from the meeting file. | Open. If Play fails too, the WAV header is the cause. |
| D112 | A confirm of a wrong name in a rename saves a voice sample under that name when *Recognize this voice* is on. A second rename does not remove it. | Known cost. Settings can forget the voice. |
| D112 | A very small voice keeps its place in the colour order when its lines show as *Them*. A colour can be skipped, and two people six places apart share a colour. | Known cost. The name is always there. |
