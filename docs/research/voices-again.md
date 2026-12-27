# Saved voices from kept audio

This is the measurement behind D144 in [DECISIONS.md](../../DECISIONS.md): when are parts of the kept
audio surely one voice? It was made on 2026-12-27 on Windows, with core v0.46 and its voice model.

## The test meetings

All speech is synthetic (Piper, the VCTK voices), so no real voice is in it.

- Ten people in pairs, three meetings for each pair. The first meeting is clean. The second sounds like a
  phone call: quiet, with noise, and no high tones. The third has the echo of a room.
- One meeting where one name stands on the lines of two people (`Mixed`).
- One meeting where Margin guessed the name (`Guessed`).
- A fourth meeting for each pair. No voice is made from it. It shows if the new voices are recognized.

## How alike two parts are

Each part has 3 to 6 seconds. The number is the cosine of the angle between two voices: 1 is the same.

| Two parts of | Pairs | Lowest | 5% | Middle | 95% | Highest |
|---|---|---|---|---|---|---|
| one person, one meeting | 272 | 0.67 | 0.73 | 0.84 | 0.91 | 0.93 |
| one person, two meetings | 1019 | 0.30 | 0.41 | 0.77 | 0.89 | 0.94 |
| two people, one meeting | 339 | -0.10 | 0.09 | 0.24 | 0.54 | 0.59 |
| two people, two meetings | 11900 | -0.12 | 0.03 | 0.20 | 0.43 | 0.65 |

One limit cannot divide them: the echo and the phone sound change a voice, and some people sound alike. So
Margin does not trust one pair. A part fits from 0.50, three of four parts must fit the
middle one, and also more than half of the parts of each meeting.

## The result

| | |
|---|---|
| Voices made again | 9 of 10 people |
| Not certain, so the person must be named once more | 1 of 10 people |
| `Mixed` and `Guessed` | no voice, as wanted |
| Right names in the fourth meetings, with the limit of core (0.65) | 9 of 10 |
| Wrong names | 0 |
| The nine right matches | 0.92 to 0.96 |
| The one person with no voice | 0.41 to the nearest other voice, so no name |

The work took 27 seconds for 12 people and 17 meetings, in a debug build and without the pauses.

## The same test with the speaker model of D149

The tables above are of the model that core v0.46 uses by default. Margin uses `community-1`.

| Two parts of | Pairs | Lowest | 5% | Middle | 95% | Highest |
|---|---|---|---|---|---|---|
| one person, one meeting | 272 | 0.59 | 0.66 | 0.80 | 0.88 | 0.92 |
| one person, two meetings | 1019 | 0.20 | 0.38 | 0.72 | 0.87 | 0.92 |
| two people, one meeting | 339 | 0.03 | 0.07 | 0.19 | 0.50 | 0.59 |
| two people, two meetings | 11900 | -0.23 | 0.00 | 0.16 | 0.36 | 0.64 |

The limits stay. 8 of 10 people got a voice, 2 must be named once more, and no name was wrong. The right matches
were 0.93 to 0.95. The work took 25 seconds.

## What this does not say

Real voices on a call can be more alike than these, and real rooms are worse. A limit that is too strict
costs a name, which the user gives once more. Nobody tried it on a real library.

## Do it again

The test `voices_lab` in `src-tauri/src/voicesagain_tests.rs` prints both tables. It needs a folder with such
meetings (`MARGIN_VOICES_LAB`) and the speaker models (`MARGIN_VOICES_MODELS`).
