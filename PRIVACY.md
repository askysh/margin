# Privacy policy

This policy covers Margin for macOS and Margin Notes for Windows. Both are the same app,
and this page calls it Margin. Akash Mishra publishes it. The source code is public at
[github.com/askysh/margin](https://github.com/askysh/margin). The website,
[margin.akashmishra.com](https://margin.akashmishra.com), has [its own section](#the-website).

Last change: 28 December 2026.

## The short version

- The app has no account, no analytics and no advertising.
- The publisher has no server that receives data from the app. The publisher cannot see your
  meetings.
- The website is separate from the app. It counts visits and some clicks, without cookies.
- Audio, transcripts and notes stay on your computer, unless you turn on Summaries or Ask,
  connect a Claude app to a folder, or the meetings folder is in iCloud Drive (on a Mac) or
  OneDrive (on Windows).
- When you add a calendar, Margin asks its provider for your meetings. It asks from your
  computer, and nothing about you goes to the publisher.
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
| Calendar events (off by default) | To offer to record, to name the meeting, to help the transcript spell names, and to put the meeting in a folder. For a recording that you start yourself, only after you say which event it is. See *Your calendar* below. | The events of the next 7 days, in Margin's own folder on your computer. The title, the start time and the names of the people of a recorded meeting stay in the meeting file and in Margin's own record of that meeting. |
| Calendar links and the key of a Google account | To ask for your events. | Only in the Keychain (on a Mac) or the Credential Manager (on Windows). |

Margin makes the transcript, the speaker separation and the voice profiles on your
computer. It does not send audio to a server.

An update can bring a better way to recognize voices. Margin then makes the saved voices again on your
computer, from the audio of meetings where you named the person. It does this only for people who
have a saved voice.

While *Suggest recording when a call starts* is on, and while a call records, Margin asks
the system which programs use the microphone. It reads the names of those programs. It gets
no sound from them and needs no permission for this. The log file on your computer can name a
call program, such as Zoom.

Margin shows a recording state for the whole time it records. On Windows, the microphone
icon of Windows also shows in the taskbar.

## Your calendar

Margin reads a calendar only when you switch on *Start notes from my calendar* and add one, in
Settings → Calendar or in setup. You can add more than one, from different providers.

**From whom.** Margin reads each calendar directly from its provider:

- **A calendar link.** Margin asks the address in the link, for example at Google or Microsoft.
  Whoever has such a link can read the calendar, so Margin shows it nowhere after you add it.
- **A Google account.** You sign in at Google, in your own browser. Margin asks for two
  permissions, and both can only read: see your events, and see the list of your calendars. It
  does not ask for your name or your profile. It shows the address of the account, which is the
  name of your main calendar.
- **The calendars on this Mac.** macOS asks for your permission. No request goes over the
  network.

**When.** While the switch is on, Margin asks each provider every 5 minutes, when your computer
wakes and when you open Settings. Like every website, the provider sees your IP address and the
time. While the switch is off, Margin asks nobody.

**What.** Margin reads the title, the start and end, the call link, the names and addresses of
the invited people and the organizer, their answers, the place, and the name of the calendar. It
looks in the description of an event only for the call link, and does not keep the description.

**What it keeps, on your computer only.**

- The events of yesterday and the next 7 days, in Margin's own folder. Margin keeps no copy of
  the events of the calendars on this Mac.
- For a meeting that you record from Margin's message: the title, the start time and the names of
  the people, in the meeting file and in Margin's own record of the meeting. A person with no name
  shows with the address. Until the meeting has its folder, Margin also keeps the addresses of
  the people and the call link. Then it deletes those.
- For a recording that you start yourself, Margin takes nothing from your calendar. It can ask
  "Is this…?" with the title of an event at that time. When you say yes, the title and the
  people of that event go into the meeting file. Until you answer, and for a week at most, Margin
  keeps the events that it asks about, with the call links and the names and addresses of the
  people.
- A code for each event that Margin offered to record, for a day, so that it does not offer it
  again. The code does not show the event.
- The names of your calendars and your choices.

**Who can get it.** The titles and names of a recorded meeting are part of the meeting. They go
to Claude when you chose that for it: through summaries, Ask or *Connect Claude*, for a folder
with a Claude account, or for every meeting when you have no folders. See the next section. The
other events of your calendar never go to Claude. That includes an event that Margin asks about,
until you say yes.

**How to remove it.** *Remove* in Settings → Calendar deletes the link or the key and the events
of that calendar on this computer. The switch off deletes the events and keeps the links. *Reset
Margin…* removes all of it. When the Keychain or the Credential Manager refuses to delete a link,
Margin says so. Meetings that you recorded stay, with their titles and names, until you delete
them.

*Remove* and *Reset Margin…* do not end the access at the provider. To end the access of Margin to
a Google account on all your computers, go to
[myaccount.google.com/connections](https://myaccount.google.com/connections). To end a private
link, make a new one at your provider.

**Google user data.** Margin's use of information received from Google APIs adheres to the
[Google API Services User Data Policy](https://developers.google.com/terms/api-services-user-data-policy),
including the Limited Use requirements:

- Margin uses it only to offer to record a meeting, to name it, to help spell the names in it and
  to put it in a folder.
- Margin gives it to nobody, except to Claude or Ollama as part of a meeting, and only when you
  chose that. Margin does not sell it and uses it for no advertising.
- The publisher cannot read it. It never reaches the publisher.
- Margin trains no model with it. When you let Claude read a meeting, the terms and the settings
  of your own Claude account apply. Some Claude accounts let Anthropic use chats to improve its
  models. Switch that off in the privacy settings of Claude before you let Claude read a meeting
  with Google calendar data.

## When data leaves your computer

Your meetings do not leave your computer unless you turn on Summaries or Ask, connect a Claude
app to a folder, or the meetings folder is in iCloud Drive or OneDrive. Summaries and Ask are off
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
- When you click *Record call* in the message for a work meeting, or say yes to "Is this…?", and then
  talk about something private, the recording is in the folder of the work meeting. Its summary
  can go to the work account. Move the meeting, or choose *No folder* for the calendar.
- In Ask, the limit to one folder is kept by Claude Code and not by the operating system. An
  error in Claude Code could let it read more.

## Other connections to the internet

- **Calendars.** Only the providers of the calendars that you added. See *Your calendar*.
- **Models.** Margin downloads the speech and speaker models from Hugging Face and GitHub.
  These requests carry no meeting data.
- **Updates.** Margin for macOS asks GitHub for the latest version. Settings → Updates
  turns this off. Margin Notes for Windows does the same when you installed it with the
  installer. A copy from the Microsoft Store gets its updates from the Store and makes no
  update request of its own.

Those services see your IP address, as with any download. The Microsoft Store has its own
privacy terms for installs and updates.

## The website

This section is about [margin.akashmishra.com](https://margin.akashmishra.com) only. The app
sends nothing to this count.

The website counts visits, so that the publisher sees which pages and downloads people use. It
uses [Umami](https://umami.is), which runs on the publisher's own server. Umami sets no cookies.

**What Umami stores for a visit.**

- The time, the page, and the page that you came from. The part of an address after `?` or `#`
  is not stored.
- Your browser, operating system, type of device, screen size and language.
- Your country, region and city. Umami works them out from your IP address.
- Three kinds of clicks: a download, with the system and the version, a copy of the Homebrew
  command, and a link to another website, with the address of that link.
- A visitor number. Umami makes it from your IP address, your browser and a secret of the
  server. It shows that two visits in one month came from the same browser. The number changes
  each month.

**What it does not store.** Umami does not store your IP address. The website never sends what
you type in the notes on the front page.

**The log of the server.** The web server of Umami has a log with the IP address and the time of
each request. The log does not say which page you visited. When the log is full, at about 30 MB,
new entries replace the oldest ones. So there is no fixed time after which an entry goes away.

**How long.** The visits have no time limit. They stay until the publisher deletes them. A backup
can hold a deleted visit for about 8 more days.

**How to say no.** Umami does not count a browser that has *Do Not Track* on. That browser still
loads the script of Umami, so its IP address is in the log of the server. To stop that too, block
`analytics.akashmishra.com`. The website works the same without it.

**GitHub.** GitHub Pages delivers the website. GitHub
[logs the IP address of each visitor](https://docs.github.com/en/pages/getting-started-with-github-pages/what-is-github-pages#data-collection)
for security. The downloads come from GitHub too.

## Other people in your meetings

A recording holds the voices of the other people in the meeting. You are responsible for
telling them and for getting their agreement where the law requires it. Margin does not
share a recording with anyone.

## Your controls

- **See your data.** Every meeting is a plain file in your meetings folder. You can open,
  copy and move it with any tool.
- **Delete a meeting.** Delete it in Margin. Margin asks first, then moves the files to
  the Trash (the Recycle Bin on Windows). It also takes the title, the people and the text
  of that meeting out of its own folder. Some things stay: the record of a recording that
  failed to process, the audio of a recording with no speech, saved voices, and the history
  that Claude Code keeps of an Ask session. For a file that you added, Margin keeps a code of its
  content, so that the phone folder does not add it again. Your calendar can hold the event of the
  meeting, and Margin's copy of the calendar has it until the day after.
- **Delete old audio.** *Keep audio* in Settings deletes the audio of a meeting after 7
  days or 30 days. The transcript and your notes stay.
- **Delete everything.** *Reset Margin…* in Settings clears Margin's settings and your
  calendars. You choose
  if it also removes the models, the saved voices and the meetings.
- **Remove a calendar.** *Remove* in Settings → Calendar. See *Your calendar*.
- **Take back a permission.** Turn off the microphone permission for Margin in the
  settings of macOS or Windows. On a Mac, Calendars works the same way.
- **Uninstall.** Uninstalling removes the app. Your meetings folder and the saved voices
  stay, because the files are yours. *Reset Margin…* can remove the voices.
- **Calendar links after an uninstall.** On Windows, the uninstaller deletes your calendar links
  and the keys of Google accounts from the Credential Manager, when you installed Margin Notes
  with the installer. An update keeps them. The copy from the Microsoft Store and the Mac app
  cannot do this. There, do a Reset or remove your calendars before you uninstall. To remove what
  stays, open the Credential Manager of Windows, choose *Windows Credentials*, and remove each
  entry with a name that ends in `com.akashmishra.margin.calendar`. On a Mac, look for that name
  in Keychain Access.

## Security

Margin keeps your files with the permissions of your user account. It does not encrypt
them itself. Use the disk encryption of your computer (FileVault or BitLocker). Downloads
use HTTPS.

## Children

Margin is a work tool. The app and the website are not directed at children. The app sends no
data about anyone to the publisher.

## Changes

A change to this policy is a change to this file. The
[history of the file](https://github.com/askysh/margin/commits/next-release/PRIVACY.md) shows
every version.

## Contact

Open an issue at
[github.com/askysh/margin/issues](https://github.com/askysh/margin/issues), or email
[mail@akashmishra.com](mailto:mail@akashmishra.com). To report a security problem, see
[SECURITY.md](SECURITY.md).
