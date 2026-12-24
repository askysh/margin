# Privacy policy

This policy covers Margin for macOS and Margin Notes for Windows. Both are the same app,
and this page calls it Margin. Akash Mishra publishes it. The source code is public at
[github.com/askysh/margin](https://github.com/askysh/margin).

Last change: 25 December 2026.

## The short version

- Margin has no account, no analytics and no advertising.
- The publisher has no server that receives your data. The publisher cannot see your
  meetings.
- Audio, transcripts and notes stay on your computer, unless you turn on Summaries or Ask,
  connect a Claude app to a folder, or the meetings folder is in iCloud Drive (on a Mac) or
  OneDrive (on Windows).
- A folder for phone recordings is off until you turn it on. Your own cloud service then
  brings the recordings from your phone. Margin only reads them.

## What Margin accesses

| Data | Why | Where it is kept |
|---|---|---|
| Microphone audio | To record a meeting, only between Start and Stop. | A `.wav` file next to the meeting file, on your computer. |
| System audio (the other people on a call) | To record a call, only between Start and Stop. | The same `.wav` file. |
| Audio files that you add, or that are in the folder for phone recordings | To transcribe them. Margin reads the file and makes a copy. It never changes, moves or deletes the original. | The copy is next to the meeting file, on your computer. |
| The transcript and your notes | They are the meeting. | A Markdown file in the meetings folder that you choose. |
| Voice profiles | To put the same name on a speaker in later meetings. | A database on your computer. |
| Your name | To label your own lines in a transcript. | Margin's settings, on your computer. |
| Calendar events (macOS only, off by default) | To offer to start notes, to name the meeting and to help the transcript spell names. Margin reads the title, the time, the attendees, the call link and the calendar name. | Margin keeps the title, the start time and the attendees of the event of a recorded meeting, in the meeting file and in its own record of the meeting on your computer. It keeps no copy of other events. |

Margin makes the transcript, the speaker separation and the voice profiles on your
computer. It does not send audio to a server.

Margin reads your calendar only when you switch on *Start notes from my calendar* in
Settings or in setup. macOS then asks for your permission. While the switch is on and
nothing records, Margin reads the events of the next minutes every 30 seconds. It also
reads them at the first piece of a recording, or when it processes a meeting that has no
pieces. It uses them to offer to start notes, to name the meeting and to help the
transcript spell names.
When a folder has rules, Margin also reads the email addresses of the invited people, to
put the meeting in its folder. It keeps no copy of that list.
The events stay on your computer. To stop this, switch the setting off, or turn off
Calendars for Margin in System Settings → Privacy & Security.

Margin shows a recording state for the whole time it records. On Windows, the microphone
icon of Windows also shows in the taskbar.

## When data leaves your computer

Nothing leaves your computer unless you turn on Summaries or Ask, connect a Claude app to
a folder, or the meetings folder is in iCloud Drive or OneDrive. Summaries and Ask are off
after setup until you choose an engine in Settings. No Claude app is connected until you
choose it.

- **Summaries.** With **Claude**, Margin gives the transcript and your notes to the
  `claude` program that you installed and signed in to. That program sends them to
  Anthropic under your own Anthropic account and Anthropic's terms. With **Ollama**,
  Margin sends them to the Ollama server at the address in Settings, which by default is
  on your own computer.
  When you chose Claude and have no folders, Margin also gives it the first lines of the
  transcript and the names of the invited people, to put names on the speakers.
  With **Ollama** and folders, a meeting that no Claude account may read (in *Not sorted*,
  in *Hidden*, or in a folder with *No Claude*) goes only to an Ollama on your own computer,
  and only to a model that runs there. A cloud model of Ollama sends the text to Ollama's
  servers. Margin gives it only meetings of a folder that has a Claude account, or any
  meeting when you have no folders.
- **Ask.** Ask runs your own `claude` program. It can read the files in your meetings
  folder, and it sends what it reads to Anthropic in the same way. It cannot write files
  or run commands.
- **Folders.** When you use folders, each folder has its own Claude account, or none. Only
  the account of a folder gets the meetings in it, for summaries and for Ask. Meetings that
  are in no folder, and hidden meetings, go to no Claude account. Margin asks the `claude`
  program for the email of each account, to show you which one is which. The sign-in stays
  in that program. Margin does not read it.
  A Note, an added file and a phone recording start in no folder, so no Claude account gets
  them until you move them. A meeting that you make from a Note goes to the folder of the Note.
- **A meeting that Claude must never get.** Write `sensitivity: restricted` in the
  properties at the top of the meeting file. Margin then does not give that meeting to
  Claude: not for a summary, not in Ask, and not through *Connect Claude*. In Ask, Claude can
  read every meeting beside it, so Ask stops for that folder until you hide or move the
  meeting. A meeting that you make from such a Note has the same mark. Ollama on your own computer can still write its summary.
- **Connect Claude.** In the settings of a folder you can connect Claude Code or Claude
  Desktop. That program can then list, search and read the meetings of that folder, at any
  time while it runs. It gets their titles, dates, lengths, people, summaries, action items,
  notes and transcripts, and your name. What it reads leaves your computer and goes to
  Anthropic under the account of that program. It cannot read other folders, *Not sorted* or
  *Hidden*, and it cannot change anything.
  With Claude Code, Margin connects the account of the folder. With Claude Desktop, Margin
  cannot see the account: whoever is signed in there can read the folder.
  Margin puts one entry in the settings of the Claude program. For Claude Desktop it keeps a
  copy of the file from before, next to it. The copy holds everything that the file held,
  also keys of other servers. Margin keeps the time of the last read, and a list
  of the connections that ended, so that none of them works again. The list has random ids
  and no names. *Disconnect* ends the access. It does not remove what Claude already read
  from that program or from Anthropic.
- **A meetings folder in iCloud Drive or OneDrive.** On a Mac, the meetings folder can be
  in iCloud Drive. The "Desktop & Documents Folders" setting of iCloud also syncs the
  default folder, in Documents. On Windows, the meetings folder can be in OneDrive. The
  service then uploads the meetings, their audio and the summaries under your own account
  and its terms. Margin does not upload them. Margin detects only these two services. When
  it detects one, Setup and Settings show a note. Margin does not detect other services,
  such as Dropbox or Google Drive. Their sync also sends the files off your computer, and
  Margin shows no note for them. Choose a folder that does not sync to stop this.
- **Phone recordings.** This is off until you switch it on in Settings and choose a folder.
  The recordings go from your phone to your computer through the cloud service of that
  folder, such as iCloud Drive, Google Drive, OneDrive or Dropbox, under your own account
  and its terms. Margin only reads the folder, and it transcribes on your computer. The
  recording stays in the cloud folder until you delete it there.

To stop Summaries and Ask, set Summaries to None in Settings, and do not use Ask. To stop a
connected Claude app, choose *Disconnect* in the settings of the folder. To stop phone
recordings, turn them off in Settings.

## What Margin still cannot promise

- Margin cannot take back what Claude already read. It stays in the history of that program
  and at Anthropic, also after you move the meeting or choose *Disconnect*.
- Whoever is signed in to Claude Desktop can read the folder that is connected there. Margin
  cannot see who that is.
- A program that runs as you can open your meeting files. The folders hold back Claude when
  Margin starts it or answers it. They do not lock the files.
- An old backup of Margin's settings brings back the old choice of a Claude account for each
  folder. Look at the settings of your folders after you restore a backup. A connection that
  ended stays ended.
- A calendar rule can put a private call in your work folder, when the call is at the time of
  a work meeting. Its summary then goes to the work account. Move the meeting, or use no rules.
- In Ask, the limit to one folder is kept by Claude Code and not by the operating system. An
  error in Claude Code could let it read more.

## Other connections to the internet

- **Models.** Margin downloads the speech and speaker models from Hugging Face and GitHub.
  These requests carry no meeting data.
- **Updates.** Margin for macOS asks GitHub for the latest version. Settings → Updates
  turns this off. Margin Notes for Windows does the same when you installed it with the
  installer. A copy from the Microsoft Store gets its updates from the Store and makes no
  update request of its own.

Those services see your IP address, as with any download. The Microsoft Store has its own
privacy terms for installs and updates.

## Other people in your meetings

A recording holds the voices of the other people in the meeting. You are responsible for
telling them and for getting their agreement where the law requires it. Margin does not
share a recording with anyone.

## Your controls

- **See your data.** Every meeting is a plain file in your meetings folder. You can open,
  copy and move it with any tool.
- **Delete a meeting.** Delete it in Margin. Margin asks first, then moves the files to
  the Trash (the Recycle Bin on Windows).
- **Delete old audio.** *Keep audio* in Settings deletes the audio of a meeting after 7
  days or 30 days. The transcript and your notes stay.
- **Delete everything.** *Reset Margin…* in Settings clears Margin's settings. You choose
  if it also removes the models, the saved voices and the meetings.
- **Take back a permission.** Turn off the microphone permission for Margin in the
  settings of macOS or Windows. On a Mac, Calendars works the same way.
- **Uninstall.** Uninstalling removes the app. Your meetings folder and the saved voices
  stay, because the files are yours. *Reset Margin…* can remove the voices.

## Security

Margin keeps your files with the permissions of your user account. It does not encrypt
them itself. Use the disk encryption of your computer (FileVault or BitLocker). Downloads
use HTTPS.

## Children

Margin is a work tool. It is not directed at children, and it collects no data from
anyone.

## Changes

A change to this policy is a change to this file. The
[history of the file](https://github.com/askysh/margin/commits/main/PRIVACY.md) shows
every version.

## Contact

Open an issue at
[github.com/askysh/margin/issues](https://github.com/askysh/margin/issues), or email
[mail@akashmishra.com](mailto:mail@akashmishra.com). To report a security problem, see
[SECURITY.md](SECURITY.md).
