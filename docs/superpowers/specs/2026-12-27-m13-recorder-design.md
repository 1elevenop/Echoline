# M13: Recorder and player (design)

Approved by the user on 2026-12-27. Steps: [ROADMAP-MIXER.md](../../ROADMAP-MIXER.md), M13.

**Goal:** record music from the mixer, one file per track, without losing sound. Then play files back into the mix.

**Not goals:** editing audio, 8-bit files, recording without the mixer engine.

## Approaches
| Approach | Result |
|---|---|
| **Chosen:** the audio thread copies the armed tracks into one memory buffer; a disk thread writes the files | A slow disk cannot disturb the sound. All tracks start and stop on the same sample. |
| Write files on the audio thread | Dropouts |
| A separate recorder program | A second clock and more delay |

## Pull requests
1. Disk thread, arm buttons (as parameters), start, stop, pause, one file per track or one mixed file.
2. Pre-record buffer, stop timer, file name rules, file sample rate.
3. MP3 (Windows Media Foundation). First check which channel counts and rates its encoder takes.
4. Player with its own input to the buses. First check which files Media Foundation opens (AIFF, RF64).
5. Recorder panel (sketch first), then the test: 8 tracks for 2 hours with no lost frame.

## Rules
- **Inputs** are recorded after gate, compressor, EQ and strip limiter, and before the fader. Fader, mute and solo do not change them.
- **Buses** are recorded as they play, with their EQ, delay, fader and limiter.
- **A1** is recorded as its own mix, also while A1 plays another bus ("Listen").
- **Slow disk:** the buffer holds 10 s (at most 256 MB). If it is full, the lost part becomes silence in all tracks, and the lost frames are counted.
- **Crash or power loss:** the header is saved and the file is sent to the disk once a second. About the last second is lost.
- Old files are never overwritten; the new one gets " (2)".
- **A1 unplugged:** the internal clock takes over and recording continues in the same file, converted if the sample rate changes. The short time in which no mix runs is not in the file.
- **AIFF** ends before 4 GB and continues in a new file without a gap. WAV and BWF become RF64.
- Arm buttons and format apply at the next start.
- A write error stops the recording, keeps what is written, and shows the reason.

## Calls made while designing
- `Recorder.mode.MultiTrack` on (default): one file per armed track. Off: all armed tracks mixed into one file. The roadmap's `mode.recbus` is then not needed: arm the bus.
- Mono files contain the average of left and right. Default format: WAV, 24-bit, stereo.
- The folder is a text, so it is not in the parameter table. The command `recorder` sets it, and the settings file keeps it. Default: `Music\Echoline`.
- File names: `2026-12-27 21-06-53 Mic.wav`, with the channel's label, else "Input 1" or "A1".
