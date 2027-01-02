# Roadmap: Echoline Mixer (M10-M19)

Goal: a fast mixer for Echoline, with a real-time engine in Rust and the features of VoiceMeeter Potato. It continues [ROADMAP.md](ROADMAP.md) (M0-M9, the cables). Approved 2026-12-27.

## Status (2026-12-27)

The user had no PC on this day, so the parts that need no PC came first. "Built" means: written and passing its tests on Linux and in CI, but not yet heard or run on a real PC.

| Step | State | Still open |
|---|---|---|
| M10.1 | Done | |
| M10.2 | Scripts built, `perf-baseline.ps1` runs in CI, `perf-in-vm.ps1` ran in the VM (see "Measured") | Run on the PC, then fill in "Measured" |
| M10.3 | Built | Check with real cables: list, tray, minimize. The app scan still runs every 2 s. |
| M10.4, M10.5 | Done | |
| M11.1, M11.2 | Built (`engine/crates/mixer`) | Used by the engine process from M11.6 on |
| M11.3 | Built (`engine/crates/io/src/wasapi.rs`): shared mode with the shortest period, exclusive mode | Any real device: CI has none, and the virtual sound card "Scream" hangs there during installation (tried once, 2026-12-27). Then delay and unplugging. |
| M11.4 | Built (`engine/crates/io`, simulated devices) | Real devices |
| M11.5, M11.6 | Built (`engine/crates/engine`): internal clock, reconnecting, command pipe, levels page, settings file | Real devices |
| M11.7 | Built (`Echoline.Core/Mixer/MixCables.cs`, button "Set up app inputs"), tested with a fake service | The six real cables in the VM, with real apps |
| M11.8 | Built (`Echoline.Gui/Mixer/`, `Echoline.Core/Mixer/`): 8 inputs above 8 buses, details at the side. CI runs the client against the real engine and saves screenshots. | Use with real sound (the user approved the look, 2026-12-27) |
| M11.9 | Built (`Echoline.Core/Mixer/AppVolumes.cs`, `AudioSessions`): volume and mute per app on an app input, 4 or up to 32 apps | Real apps on a real cable |
| M11.10 | Built: "Listen to this bus on A1" (`Bus[].Monitor`, not saved), delay per output, buffer size per device (3-20 ms), setting "Faders jump to the mouse" | Real devices |
| M11.11 | Built: package, installer, uninstaller, update check. CI builds and checks a package. No release yet. | Update from the published 1.2.1 to a newer release (`tools/upgrade-in-vm.ps1`), once there is one. `installer-in-vm.ps1` passed on 2026-12-27. |
| M11.12 | Ran in the VM on 2026-12-27 (`676cf77`): sound passes through the engine and both cables in all 4 modes, but with dropouts | The dropouts: see below |
| M12.1-12.5 | ASIO device controls, 64-channel patch, three virtual devices, test host and installer code integrated. The standalone host loaded the DLL directly. | VM installer, upgrade and uninstall, real interface, DAW and endurance gates in [the ASIO plan](PLAN-M12-ASIO.md) |
| M13.1-13.6 | Built: WAV/BWF/AIFF/MP3 writers, disk thread with a 10 s buffer, arm switches, start/stop/pause, one file per track or one mixed file, pre-record buffer, stop timer, prefix, file sample rate, player (WAV/RF64/AIFF/MP3/Media Foundation, seek, loop, gain, play-on-load), Recorder & Player panel + channel arm buttons ([design](superpowers/specs/2026-12-27-m13-recorder-design.md)). | Passed the eight-track test and shared-device round trip. See M13 for test conditions. |
| M14.1 | Six-band EQ and independent A/B memories tested through the mixer at 128 frames. All seven filter types have response tests. | Listening check with real devices |
| M14.2 | Channel panel has six bands, a frequency graph and A/B selection on hardware inputs and buses. Each bus channel has its own trim and delay. The app and engine test checks a 6 dB peak and a bank change. | Check the controls on screen and listen on real devices |
| M14.3-14.8 | DSP, channel controls and presets integrated. EQ-only recall preserves the fader. Ranges, slot indices, engine readback, patch and preset transfer tests added 2027-01-02. | Tune by ear on real devices. |
| M15.1-15.4 | Audio part built: sends and returns, reverb, multitap delay, 5-band compressor (`engine/crates/dsp`). Controls, ranges, tap tempo, per-band C5 and external FX patch names verified 2027-01-02. | Tune by ear on real devices. |
| M15.5-15.6 | Built: external FX 1 and 2 send/return over ASIO channels (pre/post fader); 34-channel insert ASIO device (one program) in the virtual driver, routed through `Patch.insert[]` pre-FX or after FX (`Patch.PostFxInsert` in `mix.rs`, 5 lanes at 12-16, registered class 4 `Echoline Insert`). Test host covers 34-channel loopback and a refused second program; engine tests cover pre/post insert, external returns, recorder, player and VBAN alongside an ASIO clock. | Real ASIO interface, DAW insert host, tune by ear. |
| M16 | Voice DSP and controls integrated. Denoiser, pitch, chorus, phaser, binaural, color and karaoke isolation, bypass and latency verified 2027-01-02. | Check sound on real devices. |
| M17 | Scenes, macros, MIDI mapping, streamer controls and mixer CLI integrated. Scene round trips, script timing, MIDI modes, macros, CLI commands, streamer bindings and the remote gain limit covered by tests 2027-01-02; streamer view is in the preview screenshots. | Check physical MIDI devices and remote workflows. Not built: M17.5 audio/HID/gamepad triggers and system actions, M17.6 remote-control DLL (`engine/crates/remote`). |
| M18.1 | Built (`engine/crates/vban`): clean-room VBAN protocol codec, fuzz tests, `vban.Enable` parameter (default off), no firewall changes | See the transport and message checks below |
| M18.2 | Built (`engine/crates/engine/src/vban.rs`, `graph.rs`, `mixer`): 8 in / 8 out UDP audio streams, 1-8 ch, 16/24-bit, 11-96 kHz, 5 quality levels, error lights; tested over UDP loopback | Test with a second endpoint, verify broadcast and ping, finish password streams |

## Progress and next steps (2027-01-02)

**Done on the integration branch (`claude/youthful-newton-sn1xns`, pushed to PR #14, draft):**
- Integration commit `bc79177` pushed; PR #14 title/body updated for M10-M18. CI fixes: rustfmt, Rust 1.100 lints (`chunks_exact`, `items_after_test_module`, unused enumerate index), Linux-target type inference and cfg warnings.
- New tests: manager dynamics/limiter ranges, slot indices and readback; sends/returns, effect controls and tap tempo; channel preset scope and device independence. Engine bus-mode and virtual-strip-mode parameter mapping; voice processor isolation, bypass and latency. They caught and fixed an audio-callback allocation in `BusMode::matrix` (`.concat()` → static arrays, checked under `no_alloc`).
- Local checks: engine workspace tests, rustfmt and clippy pass on Windows and the Linux target; manager 222/222 pass in a non-elevated session (test-only pipe ACL helper for the pipe tests).
- Completion plan: 6 of 9 tasks checked off (M14.3-7, M14.8, M15.1-4, M15.5-6, M16, M17).

**Remaining (see [the completion plan](superpowers/plans/2027-01-01-mixer-completion.md)):**
1. ~~**M15.5-6** — ASIO routing vs recorder/network paths; external returns and insert timing in the test host.~~ Done 2027-01-02: external returns coexist with recorder, player and VBAN; insert device and 34-channel routing tested in the test host and engine.
2. ~~**M17** — scene round trips and script timing, then MIDI/macro/remote/streamer wiring checks.~~ Done 2027-01-02: scene round trips, script timing, MIDI modes, macros, CLI mixer commands, remote gain limit and streamer bindings tested. *(Physical MIDI/triggers still need hardware.)*
3. **M18.3-5** — discovery, stream types, MIDI/text, sender permissions and password streams on loopback; second-endpoint interoperability. *(Mostly local; second endpoint needs hardware.)*
4. **M11.12 + M12.5** — VM: pauses/latency, `engine-in-vm.ps1` short and endurance, signed install/upgrade/uninstall with engine and ASIO DLL, standard-user update, DAW one-hour test. *(Needs elevated Hyper-V access to `VCable-Test`; currently denied.)*
5. **M19** — cable clock sync (driver change; ask before touching the four read-only files), endpoint mapping, measured performance, signed upgrade. *(Last; needs VM.)*

**Hardware note:** real-device engine tests run on the host without turning off Secure Boot or installing the driver (the engine is user-mode WASAPI/ASIO). The virtual ASIO DLL is user-mode too; registering it needs admin and trusting the test certificate. Test-mode/Secure Boot-off applies only to the cable kernel driver, which stays in the VM. Release/merge waits for the M11.12 gate; releases are built on this host.

## Consolidation checks (2027-01-02, Windows x64)

The local integration uses `m14-eq` at `12a26646cb16` as its parent. It keeps the newer recorder, effects, network and manager changes. The EQ editor now waits for A/B writes and discards stale responses. The band selector displays the band number.

- **Build and software tests.** The engine, CLI and WPF manager built in the isolated checkout and in the main folder. Ring and cable simulation passed. The release Rust workspace reported 200 passes in each checkout. The two sound-device tests return early without their opt-in variables. The ASIO linker emitted LNK4104 for the two COM exports. The standalone ASIO host passed 100 lifecycles and 4096 sample-exact loopback frames in each checkout. No host registration.
- **Manager.** 189 of 196 tests reported passing with `ECHOLINE_ENGINE` set. The six service pipe server failures and one service command round trip also failed on the original M14 snapshot. Windows denied creation of additional pipe instances in this session. Rerun them under the service test account or an administrator token. The focused run passed 22/22, including live EQ recall and the first read after a bank change. Release ZIP and Internet checks were opt-in and were not exercised. Preview generated 58 images, including both mixer themes.
- **Network.** UDP audio loopback, error indicators, persistence, explicit message senders and rate/quality checks passed. After an initial timeout, the packet-gap test now waits for the receiver to bind. All five network tests passed four more times in isolation and three more times in the destination. The app includes stream settings and discovery on open ports.
- **Follow-up checks (2027-01-02, after `bc79177`).** Manager: 222 of 222 pass in a non-elevated session (the pipe tests now get a test-only ACL granting the current user `FILE_CREATE_PIPE_INSTANCE`; the service's real ACL is unchanged); engine: all workspace tests, clippy and rustfmt pass on Rust 1.100.1. New mixer tests cover dynamics/limiter parameter names, ranges, defaults and readback, sends/returns and effect controls including tap tempo, channel preset scope and device independence, and every bus and virtual-strip mode value. They found and fixed an audio-callback allocation in `BusMode::matrix` (up-mix modes used `.concat()`; now static arrays, checked under `no_alloc`).
- **Open checks.** Hyper-V denied access to VCable-Test. VM cable routing, signed install/upgrade/removal, real-device playback and recording, external network interoperability, DAW operation and the one-hour run remain open. Earlier VM measurements below describe older builds.

**VM runs, 2026-12-27** (`fef6e2b` and `676cf77`; reports on the PC in `out\pc-report` and `out\vm`):
- **CI:** all checks of `676cf77` passed.
- **Shared-mode latency: the test was too strict.** The Windows mixer changes samples by 1 step (16 bits) at most and fades a new stream in over 10 ms; the rejected runs that were measured lost and repeated nothing. `echoline_test` now accepts exactly that and still fails on lost, repeated or wrong audio. About 11.2 ms, the same from the remote session and the signed-in desktop. `latency-in-vm.ps1` has not run again with the new tester.
- **Exclusive mode, default period:** 5 of 5 runs, median 10.7 ms (10.4-12.1).
- **Exclusive mode, 3 ms: depends on the VM's timing.** 5 of 5 runs failed at 19:40, then 25 of 25 passed on an idle VM (3.0 ms). With both processors of the VM busy, normal, time-critical and "Pro Audio" thread priority all failed; the real-time process class passed 3 of 3, before the pauses below were measured. No fault was found in the driver, but a late timer DPC is not ruled out.
- **The VM itself pauses.** A real-time thread that wakes every 1 ms was held up 6 times in 15 s on the idle VM (6.5-9.0 ms), and 72 times over 10 ms (longest 20.4 ms) in 125 s of the engine test. Until this is solved, dropouts in this VM (2 processors) say little about Echoline.
- **Why it pauses (step 2, `tools\pauses-in-vm.ps1`):** this PC's programs take the processors. Client Hyper-V uses the root scheduler, so the VM's processors are normal host threads. When the VM is busy, Windows drops such a thread from priority 15 to 1 for 8-11 ms (seen in the host trace; probably a limit on processor time). If no host processor is free then, the VM stands still. With one VM processor kept busy for 10 s: 90-183 pauses of 3 ms or more while a Brave page used about 125% of a processor; 13 on processor 1 after it was closed, but 92 on processor 0 in the same run, with a compiler running. This PC itself: at most 3.6 ms. A run on a really quiet PC is still missing. Processor reserve and weight do not work with this scheduler. Windows sees only 6 of the 12 cores of this PC.
- **Mixer engine (`engine-in-vm.ps1`, run twice): sound passes through the engine and both cables in all 4 modes**, at the right speed. Both runs failed on dropouts only: 0-22 per 15 s, but in the second run A1 in exclusive mode counted 4619 (3 ms) and 1382 (10 ms), which is about 92% of all periods.
- **Engine fault, fixed in the code, not yet checked in the VM:** in exclusive mode, one missed period left the count of written frames behind the device clock for good. Then every later period counted as an underrun, and `time` was wrong too. In a simulated device, 200 misses gave 9752 underruns with the old math and 200 with the new one (`engine/crates/io/src/position.rs`). The corrected time then made the link (`link.rs`) overcorrect, with new dropouts seconds later; it now drops what is too old at once. The position lag of a device is learned from its first 32 periods. `engine/crates/io/tests/held_up.rs` covers this. Simulated only: exclusive mode has not run with this code on a real device or in the VM.
- **First run on real devices (step 4, this PC, silent, shared mode):** headphones (Realtek USB) as A1, 10 ms blocks, 22 ms by the engine's own count: 0 dropouts in 60 s. With the LG screen (HDMI) as A2: 0 in 45 s on both. After 5 freezes of 30-50 ms, no new dropouts in the next 30 s. In shared mode the counter of A1 misses some dropouts (2 counted for 5 freezes). Still open: exclusive mode, microphone, unplugging, measured delay, real apps.

Next, in this order:
1. Run `engine-in-vm.ps1` again (elevated) with the fixed engine. Dropouts from the VM's pauses can remain; in the two exclusive runs, the count of `Bus[0]` must stay small after a miss, not reach thousands. A count of 0 proves nothing.
2. VM pauses: cause found (above). Run timing tests only with no build and no busy browser page on this PC. The user decides whether to turn on the other processor cores. Then run `latency-in-vm.ps1` and `latency-in-vm.ps1 -PeriodMs 3` again, with `pauses-in-vm.ps1` before them.
3. Done 2026-12-27: `tools\installer-in-vm.ps1` passed, 27 of 27 checks (install, repair, unattended update, uninstall; the update and the uninstaller stop a running engine). Built from `d6362b6` plus the uncommitted engine changes of that day. Not proven: that an update replaces the engine file, because the test installs and updates from the same files.
4. Real devices and real apps with the user. Run `tools/engine-in-vm.ps1 -Endurance` in elevated PowerShell after the short routing check. It measures four 15-minute windows with one CPU worker in the guest. A1 must report 144 frames (3 ms, the cable's minimum exclusive period) at 48 kHz. Check the dropout counts and the gate of M11. Device buffer times in the report are separate from measured end-to-end latency.

## Decisions by the user (2026-12-27)

| Topic | Choice |
|---|---|
| Rust | New audio engine only. The driver stays C. The app, CLI and service stay C#. |
| Speed goals | Lower delay, no dropouts, lighter app |
| First use | Music and recording: ASIO and the recorder come early |
| Rare extras | Skipped: screen sharing (VBAN-Frame), DMX, GPIO, VBAN chat, VBAN-2-Server |

Why the driver stays C: the cable adds only its safety margin, 2 frames (0.04 ms at 48 kHz), and is bit-exact. The delay comes from Windows buffers and from the mixer.

## Design

```
 Mics / line in ──WASAPI or ASIO──┐                          ┌─► A1..A5  speakers, headphones
 Apps ─► 3 cables "Mix In 1-3" ───┤   echoline-engine.exe    ├─► B1..B3  cables "Mix Out 1-3" ─► OBS, Discord
 DAW  ─► virtual ASIO ────────────┼─► 8 strips × 8 buses ────┼─► virtual ASIO ─► DAW
 Network ─► VBAN in ──────────────┘   (Rust, real time)      ├─► recorder
                                        ▲            │       └─► VBAN out
                      commands: named pipe           meters: shared memory
                                        │            ▼
                     EcholineManager (WPF) · echoline CLI · MIDI · macros · remote DLL

 EcholineSvc (existing) still creates and changes the cables. The driver is not changed until M19.
```

**Main decisions**
1. **The engine is its own user process**, not part of the service. A service runs in session 0, away from the user's microphone permission and app volumes. If the window closes or crashes, the sound continues.
2. **Output A1 is the master clock.** Its callback runs the whole mix. Other devices use lock-free ring buffers plus a resampler that follows clock drift. With no A1 device, an internal clock runs.
3. **Real-time rules (never break):** no memory allocation, lock, file, log or system call in the audio callback. Use MMCSS "Pro Audio" priority, 32-bit float, flush denormals to zero, and smooth every parameter change. A test fails if the callback allocates.
4. **One parameter table.** Each control has one name, range and default (for example `Strip[0].Gain`, -60..+12 dB). The app, CLI, MIDI, macros, scenes and remote API all use this table. A new control is then available everywhere.
5. **Clean-room work.** Use the public manual and the public VBAN specification only. Do not copy VB-Audio's code, artwork or product names.
6. **License:** the repo is GPLv3. Since October 2025 the ASIO SDK has a GPLv3 option. Step 12.1 reads the exact terms before any ASIO code is written.

**New code**

| Path | Content | Tests run on |
|---|---|---|
| `engine/crates/dsp` | EQ, compressor, gate, limiter, FX. No `unsafe`. | Linux + Windows |
| `engine/crates/mixer` | Parameter table, routing, bus modes, scenes, offline render | Linux + Windows |
| `engine/crates/vban`, `record` | Network protocol; WAV/BWF/AIFF writers | Linux + Windows |
| `engine/crates/io` | WASAPI, ASIO, drift correction | Windows |
| `engine/crates/engine` | `echoline-engine.exe` | Windows |
| `engine/crates/asio-driver`, `remote` | Virtual ASIO DLL; remote-control DLL | Windows |
| `manager/Echoline.Core/Mixer/` | Engine client (pipe + shared memory) | xunit |
| `manager/Echoline.Gui/Mixer/` | Mixer pages as separate controls (`MainWindow.xaml` is already 554 lines) | `--preview` mode |

**Reuse:** `ServiceProtocol.cs` / `PipeServer.cs` (JSON-line pattern, size limit, pipe ACL), `CableChanges.cs` (create the mix cables without admin), `CableMonitor.cs` (glitch counters), `AudioSessions.cs` (apps on a strip), `MeterBallistics.cs`, `SegmentMeter.cs`, the themes, `echoline_test` and the `*-in-vm.ps1` scripts.

## Speed targets
These are targets, not results. M10 measures the start point, and M11 checks them.

| Item | Target |
|---|---|
| Mic → headphones, shared mode | ≤ 10 ms, if both devices support periods of 3 ms or less |
| Mic → headphones, exclusive mode or ASIO (64-128 frames) | about 5 ms |
| Devices that only support 10 ms periods | about 25-30 ms. Windows sets this limit; use exclusive mode or ASIO. |
| Dropouts | 0 in 1 hour at 128 frames with other CPU load |
| Engine CPU, full 8×8 mix with EQ and dynamics | < 5% of one core at 48 kHz |
| App | Faster start and lower idle CPU than 1.2.1; no meter work while hidden |

### Measured

| Item | 1.2.1 | Now | Where |
|---|---|---|---|
| App start, CPU, memory on the user's PC | waiting for the run | | `tools\perf-baseline.ps1` |
| Same with 4 real cables: start, median of 5 | 925 ms | 866 ms (-6%) | VM, 2 processors, `tools\perf-in-vm.ps1`, 2026-12-27 |
| First start (one measurement each) | 5.9 s | 7.7 s | same |
| CPU, window open, last seconds | 2.1% | 2.0% (no clear difference) | same |
| CPU, minimized / in the tray | 2.8% / 2.5% | 0% / 0.05% | same |
| Private memory, window open / in the tray | 60 / 61 MB | 65 / 59 MB | same |
| Mix core, 8 x 8 | - | 2.5% of a core at 48 kHz | Linux cloud machine, `bench` |
| Mix core, all EQ and dynamics on | - | 5.6% at 48 kHz, 23% at 192 kHz (target: < 5% at 48 kHz) | same |
| Same, plus reverb and delay with 8 taps | - | 9.0% at 48 kHz | same |
| Clock link, ±200 ppm drift | - | 0 lost frames, noise -76 dB, speed steps < 1 ppm | simulation, `engine/crates/io/tests/drift.rs` |

**App, 1.2.1 against the new build (CI, Windows Server, `--preview`, 2026-12-27):**

| Item | 1.2.1 | New |
|---|---|---|
| Start, median of 5 | 688 ms | 583 ms (-15%) |
| First start | 845 ms | 694 ms (-18%) |
| CPU, window open, last 7 s | 3.3% and 1.9% (same build twice) | 1.9% |
| CPU in the tray | 0% | 0% |
| Private memory, window open | 70 and 74 MB | 78 MB |
| File size | 155 MB | 171 MB |

ReadyToRun costs memory and disk for the faster start. The CPU of the open window varies more between two runs of one build (2.1% to 5.3%) than between the builds, so CI cannot show a difference; measure it on the user's PC.

## Steps

Each step is one small pull request. Each milestone ends with something usable, and starts with a short detailed plan that the user approves.

### M10: Measure, prepare, lighter app
1. Add this roadmap with the full parameter table. Update `CLAUDE.md` and `AGENTS.md`. **Done 2026-12-27.**
2. Add `tools/perf-baseline.ps1`: app start time, idle CPU, memory. Record the 1.2.1 numbers.
3. Lighter app: publish with ReadyToRun; replace the 2-second list and app scans with Windows notifications where possible. Measure again.
4. Create the Rust workspace, `tools/build-engine.ps1`, and CI jobs (format, clippy, tests on Linux and Windows).
5. Add the test tools: offline render, "no allocation" check, golden-audio comparison, benchmarks.

### M11: Working mixer (first usable version)
1. Parameter table, state, and JSON load/save.
2. Mix core: 8 strips, 8 buses, gain, mute, solo, mono, and a separate gain per strip and bus (submix). Ramps on every change.
3. WASAPI output and input: event-driven, small periods (IAudioClient3), optional exclusive mode.
4. Clock drift: ring buffers plus adaptive resampler. A simulation test with ±200 ppm drift, like `cable_sim_test.c`.
5. Internal clock, device unplug and automatic restart, dropout counters.
6. Engine process: single instance, control pipe (current user only), shared-memory meters.
7. Create the 3 "Mix In" and 3 "Mix Out" cables (48 kHz float, 8 channels) through the existing service.
8. Mixer page: strips, faders, bus buttons, meters, device pickers, labels, submix view, SEL.
9. App volume and mute on virtual strips (first 4 apps, expands to 32).
10. Bus monitor, slider mode (absolute/relative), delay per output (0-500 ms), settings page with buffer sizes.
11. Installer, updater and signing: add the engine to `make-release.ps1`, `Install.ps1`, `Uninstall.ps1` and `Updates.SignedFiles`.
12. VM test `tools/engine-in-vm.ps1`: routing, 1-hour run, latency. **Gate: the speed targets.**

### M12: ASIO
1. Check the ASIO SDK license terms and record them in `NOTICE.md`.
2. ASIO device as A1: buffer size, sample rate, control panel button.
3. ASIO patch: connect strips and buses A2-A5 to any channels, up to 64.
4. Virtual ASIO driver: 3 devices, 8 in and 8 out, up to 4 programs each. 64-bit only.
5. Installer registration, and a test with a DAW.

### M13: Recorder and player
1. Writers: WAV, BWF, AIFF at 16/24/32-bit, 1-8 channels, on a disk thread with a large buffer.
2. MP3 recording (32-320 kbps), using Windows Media Foundation.
3. Sources: pre-fader inputs or any bus. Arm buttons. One file per track option.
4. Pre-record buffer, stop timer, file name and folder rules, separate file sample rate.
5. Player: WAV, AIFF, MP3, M4A, MP4, MOV, AVI, WMA, WMV. Position, loop, gain, play on load.
6. Recorder panel. Test: 8 tracks for 2 hours with no lost frame.

**M13 checks on Windows, 2026-12-27.** The panel opened in Light and Midnight at 1920×1080, 1366×768 and 960×620. The live manager test used the release engine. Run the following from `engine/` in separate PowerShell sessions.

- **Recording continuity.** Set `$env:ECHOLINE_ENDURANCE_TEST='1'` and run `cargo test --release --locked -p echoline-engine --test recorder eight_tracks`. All eight 16-bit stereo WAV files contained 345,600,000 frames each at 48 kHz with zero lost frames. The simulated clock ran at up to 20× playback speed, covering two hours of audio in about six minutes and writing 11 GB of temporary files.
- **Shared device.** Set `$env:ECHOLINE_RECORDER_DEVICE_TEST='1'` and run `cargo test --release --locked -p echoline-engine --test program record_and_play_with_a_device_clock`. The default Windows playback device supplied the clock. The test played a signal on an unconnected mixer bus, recorded that bus and verified the signal in the saved file with zero frames lost. The separate exclusive-mode clock check could not open the default device.

### M14: Strip and bus processing
1. EQ core: 6 bands, 7 filter types, 20 Hz-20 kHz, A/B memory.
2. Strip EQ (stereo) and bus EQ (8 channels, trim ±24 dB and delay 0-500 ms per channel). EQ window with graph.
3. Compressor: simple knob 0-10 plus all details (gain, ratio 1-8, threshold, attack, release, knee, make-up).
4. Gate: simple knob plus details (threshold, damping, band-pass sidechain, attack, hold, release).
5. Limiters on strips (-40..+12 dB) and buses (-20..0 dB): fast type and 5 ms look-ahead type.
6. All 14 bus modes: normal, mix down A/B, stereo repeat, composite, up mix TV/2.1/4.1/6.1, left/right/center/LFE/rear only. Mono and L/R swap.
7. Virtual strip tools: 3-band EQ, 5.1 pan, strip modes, center mute (M.C.).
8. Composite patch (pre or post fader). Copy, paste, reset, load and save for strips and EQ.

### M15: Studio effects
1. Send and return paths, with pre/post fader buttons.
2. Reverb: 30 presets, pre-delay, early reflections, decay, 3-band EQ, A/B.
3. Multitap delay: 8 stereo taps, tempo, tap tempo, note lengths, feedback, filters, A/B.
4. 5-band compressor/limiter, selectable in place of the delay.
5. External effects 1 and 2 through ASIO channels.
6. Insert ASIO driver (34 channels, 1 program), pre or post effects, so a plug-in host can process each strip.

### M16: Voice effects
1. Denoiser (RNNoise type). It adds about 10 ms to that strip only, and nothing when off.
2. Voice changer: pitch and 3 formants (±12 semitones), dry/wet, 8 presets.
3. Color panel (tone) and modulation panel (chorus, phaser).
4. 3D position panel (binaural).
5. Karaoke: 4 voice-removal types.

### M17: Scenes and control
1. 64 scenes: name, comment, recall keys F1-F24, import and export. Load settings at startup.
2. Script language: `Strip[0].Gain=-10;`, `+=`, `FadeTo`, `FadeBy`, `Wait`, load, save, restart.
3. MIDI: learn, 2 inputs, feedback F/FF, push-to-talk, control modes, map files.
4. 80 macro buttons: push or 2-position, color, image, press and release scripts, keyboard triggers.
5. More triggers: audio level (auto ducking), HID, game controller. System actions: start a program, send keys, send MIDI.
6. Remote DLL (C API: get, set, levels, audio callback) and `echoline mixer get/set/run` in the CLI.
7. Streamer view: small window with labeled strips and buses only.
8. App options: volume keys, lock the window, always on top, start with Windows, remote gain limit 0 dB.

### M18: Network audio (VBAN)
1. Protocol code from the public specification, with fuzz tests. Off by default; the installer opens no firewall port.
2. 8 streams in and 8 out: 1-8 channels, 16/24-bit, 11-96 kHz, 5 network quality levels, error lights.
3. Host names, broadcast, stream discovery, ping.
4. MIDI and text streams. Remote control needs a permitted sender address.
5. Password streams between Echoline computers, with standard encryption. **VB-Audio's password format is not public, so these streams work only between Echoline computers.**

### M19: Finish, and release 2.0
1. Cable clock sync (Potato's "VAIO sync"): the engine trims each cable clock to follow A1, so no resampler is needed. This is the only driver change. Keep one clock per cable; pass `ring_test`, `cable_sim_test`, Driver Verifier and all VM tests first.
2. Windows audio map: devices, apps, levels and paths on one page.
3. Final speed pass: profile, compare with the M10 numbers, 24-hour run.
4. Docs, screenshots, upgrade test from 1.2.1, release 2.0.0.

## Differences from Potato
- **WASAPI and ASIO only** for devices. The engine does not open MME or KS devices; they show up as WASAPI too. Apps that use MME or DirectSound still work with the cables.
- **Windows 11 x64 only**, as today.
- Rates 32, 88.2 and 176.4 kHz work in the engine, but the cables keep their 4 rates and are resampled.
- Effects do the same jobs with the same controls. They will not sound identical.
- **Included without extra cost:** any extra cable can be a device on strips 1-5 or buses A1-A5 (Potato sells this as "VAIO Extension").

## Risks

| Risk | Action |
|---|---|
| Real devices behave differently from the VM | The engine needs no driver install, so test it with real devices on the host |
| Virtual ASIO with many programs is hard | Do one program first, then 4 |
| Too many features before a release | Release after each milestone (1.3, 1.4, ...); use GitHub pre-releases for tests, because the updater ignores them |
| 64 steps drift from the plan | Write a short detailed plan at the start of each milestone, for the user's approval |

## How we check each step
- **In a cloud session or on Linux:** Rust tests, clippy, benchmarks and offline audio renders. CI builds and tests the Windows parts, the app and the driver.
- **On the user's computer:** VM scripts on the Windows 11 VM, and listening tests with real devices and an ASIO interface. The driver is never installed on the host.
- **Every milestone:** existing tests stay green (`build-manager.ps1`, `ring_test`, `cable_sim_test`), then `engine-in-vm.ps1`, `latency-in-vm.ps1`, `installer-in-vm.ps1`, `standarduser-in-vm.ps1`.
- The four read-only files are not changed. If a step needs one, ask first.

## Engine commands

`echoline-engine.exe` listens on `\\.\pipe\EcholineEngine-<session>`, only for the user who runs it. One JSON object per line, at most 64 KB; the answer has `"ok"` and, on a problem, `"error"`. Settings are in `%APPDATA%\Echoline\mixer.json`. Try it with `echoline-engine --ask '{"verb":"status"}'`.

| Verb | Fields | Answer |
|---|---|---|
| `version` | | `protocol`, `version` |
| `devices` | | `devices`: `id`, `name`, `input`, `default` |
| `open` | `slot` (`Strip[0]`, `Bus[0]`), `id` or null, `exclusive`, `periodMs` | |
| `get`, `set` | `name`, `value` (table below) | `value` |
| `eq` | `slot` (hardware strip or bus), `channel` (zero-based) | `db` has 301 filter response samples from 20 Hz to 20 kHz, 100 per decade, before bypass, trim and delay |
| `label` | `slot`, `text` | |
| `save`, `load` | `settings` | `settings` |
| `status` | | `rate`, `clock`, `frames`, `devices` with `state`, `latencyMs`, `dropouts`, `periodMs` |
| `stop` | | |

Levels are in the shared memory `Local\EcholineEngineLevels`; `engine/crates/engine/src/levels.rs` describes the layout.

---

## Appendix: parameter table

This is the reference for the one parameter table (main decision 4). The names, ranges and features to match come from the public Potato user manual, version 3.1.3.4. Rows marked **E** are Echoline's own choice, because the manual gives no name or range.

Rules:
- `i` = strip or bus, 0-7. Strips 0-4 are hardware, 5-7 are virtual. Buses 0-4 are A1-A5, 5-7 are B1-B3.
- `c` = channel 0-7, `k` = EQ band 0-5. On/off values are 0 or 1.
- "HW" = hardware strips only. "V" = virtual strips only.
- The step that adds a parameter also settles its default and its smoothing time.

### Strip[i]

| Parameter | Range | For | Step |
|---|---|---|---|
| `Label` | text | all | 11.8 |
| `Gain` | -60..+12 dB | all | 11.2 |
| `GainLayer[bus]` (submix) | -60..+12 dB | all | 11.2 |
| `A1`-`A5`, `B1`-`B3` (send to bus) | on/off | all | 11.2 |
| `Mute`, `Solo`, `Mono` | on/off | all | 11.2 |
| `FadeTo`, `FadeBy` | (dB, ms) | all | 17.2 |
| `Device.wasapi`, `Device.asio` | device name | HW | 11.3, 12.2 |
| `App[n].Gain`, `App[n].Mute` | 0..1, on/off | V | 11.9 |
| `AppGain`, `AppMute` (by app name) | (name, value) | V | 11.9 |
| `Limit` | -40..+12 dB | all | 14.5 |
| `EQ.on`, `EQ.AB` | on/off, A/B | HW | 14.2 |
| `EQ.channel[c].cell[k].on` | on/off | HW | 14.2 |
| `EQ.channel[c].cell[k].type` | 0..6: peak, low pass, high pass, low shelf, high shelf, notch, band pass **E** | HW | 14.1 |
| `EQ.channel[c].cell[k].f` | 20..20000 Hz | HW | 14.1 |
| `EQ.channel[c].cell[k].gain` | -36..+18 dB | HW | 14.1 |
| `EQ.channel[c].cell[k].q` | 0.1..100 **E** (Potato: 1..100) | HW | 14.1 |
| `EQGain1`, `EQGain2`, `EQGain3` | -12..+12 dB | V | 14.7 |
| `Mode` (channel mode) | 0..14 **E**: normal, mono, repeat mono, then the bus modes without composite | V | 14.7 |
| `MC` (mute center) | on/off | V | 14.7 |
| `Karaoke` | 0 = off, 1..4 | strip 6 | 16.5 |
| `Pan_x`, `Pan_y` | -0.5..+0.5, HW: y 0..1 | all | 14.7, 16.4 |
| `Color_x`, `Color_y` | -0.5..+0.5, 0..1 | HW | 16.3 |
| `fx_x`, `fx_y` (modulation) | -0.5..+0.5, 0..1 | HW | 16.3 |
| `Comp` (simple knob) | 0..10 | HW | 14.3 |
| `Comp.GainIn`, `Comp.GainOut` | -24..+24 dB | HW | 14.3 |
| `Comp.Ratio` | 1..8 | HW | 14.3 |
| `Comp.Threshold` | -40..-3 dB | HW | 14.3 |
| `Comp.Attack` | 0..200 ms | HW | 14.3 |
| `Comp.Release` | 0..5000 ms | HW | 14.3 |
| `Comp.Knee` | 0..1 | HW | 14.3 |
| `Comp.MakeUp` | on/off | HW | 14.3 |
| `Gate` (simple knob) | 0..10 | HW | 14.4 |
| `Gate.Threshold` | -60..-10 dB | HW | 14.4 |
| `Gate.Damping` | -60..-10 dB, or off (full cut) | HW | 14.4 |
| `Gate.BPSidechain` | 100..4000 Hz, 0 = off | HW | 14.4 |
| `Gate.Attack` | 0..1000 ms | HW | 14.4 |
| `Gate.Hold`, `Gate.Release` | 0..5000 ms | HW | 14.4 |
| `Denoiser`, `Denoiser.Threshold` | 0..10 | HW | 16.1 |
| `Denoiser.Bypass` | on/off | HW | 16.1 |
| `Pitch.On` | on/off | HW | 16.2 |
| `Pitch.DryWet` | -100..+100 % | HW | 16.2 |
| `Pitch.PitchValue` | -12..+12 semitones | HW | 16.2 |
| `Pitch.LoFormant`, `MedFormant`, `HiFormant` | -12..+12 semitones | HW | 16.2 |
| `Pitch.RecallPreset` | 0..7 | HW | 16.2 |
| `Reverb`, `Delay`, `Fx1`, `Fx2` (send) | 0..10 | HW | 15.1, 15.5 |
| `PostReverb`, `PostDelay`, `PostFx1`, `PostFx2` | on/off | HW | 15.1, 15.5 |

### Bus[i]

| Parameter | Range | Step |
|---|---|---|
| `Label` | text | 11.8 |
| `Gain` | -60..+12 dB | 11.2 |
| `Mute` | on/off | 11.2 |
| `Mono` | 0 = off, 1 = mono, 2 = swap L/R | 11.2, 14.6 |
| `Sel`, `Monitor` | on/off | 11.8, 11.10 |
| `FadeTo`, `FadeBy` | (dB, ms) | 17.2 |
| `Device.wasapi`, `Device.asio` (A buses) | device name | 11.3, 12.2 |
| `Limit` | -20..0 dB | 14.5 |
| `EQ.on`, `EQ.AB`, `EQ.channel[c].cell[k].*` | as on strips, 8 channels | 14.2 |
| `EQ.channel[c].Trim` | -24..+24 dB | 14.2 |
| `EQ.channel[c].Delay` | 0..500 ms | 14.2 |
| `ReturnReverb`, `ReturnDelay`, `ReturnFx1`, `ReturnFx2` | 0..10 | 15.1, 15.5 |
| `mode.*` (one of 14, below), or `mode` | on/off, or 0..13 **E** | 14.6 |

**Bus modes.** Stereo input is L/R; surround input is FL, FR, FC, SW (LFE), RL, RR, SL, SR.

| Mode | Output |
|---|---|
| `normal` | All 8 channels unchanged |
| `Amix` | L = FL + 0.7 FC + SW + RL - SL; R = FR + 0.7 FC + SW - RR + SR |
| `Bmix` | L = FL + 0.7 FC + SW + RL + SL; R = FR + 0.7 FC + SW + RR + SR |
| `Repeat` | L/R copied to channels 3+4, 5+6, 7+8 |
| `Composite` | 8 channels from the composite patch |
| `TVMix` | 7.1 from stereo: FC = 0.2 (L+R), SW = 0.5 (L+R), RL = SL = 0.7 (L-R), RR = SR = 0.7 (R-L) |
| `UpMix21` | Stereo + SW = 0.5 (L+R) |
| `UpMix41` | 2.1 + rear = L/R |
| `UpMix61` | 4.1 + side = L/R |
| `LeftOnly`, `RightOnly`, `CenterOnly`, `LFEOnly` | That channel on both L and R |
| `RearOnly` | RL/RR on L/R |

The manual prints "RL" as the first term of R in both mix-down formulas. That looks like a misprint for FR, so this table uses FR. Check it by ear in step 14.6.

### Effects

| Parameter | Range | Step |
|---|---|---|
| `Fx.Reverb.On`, `Fx.Reverb.AB` | on/off, A/B | 15.2 |
| `Fx.Reverb.Preset` **E** | 0..29: 10 types (booth, room, studio, chamber, plate, club, stage, hall, arena, cathedral) x small, medium, large | 15.2 |
| `Fx.Reverb.Dry`, `Wet` **E** | -60..0 dB | 15.2 |
| `Fx.Reverb.PreDelay` **E** | 0..1000 ms | 15.2 |
| `Fx.Reverb.EarlyRef` **E** | 0..10, 5 = as in the preset | 15.2 |
| `Fx.Reverb.Decay` **E** | 0.5..2.0 x preset time | 15.2 |
| `Fx.Reverb.EQ[0-2].f`, `gain`, `q` **E** | low shelf, middle, high shelf; ranges as strip EQ | 15.2 |
| `Fx.Delay.On`, `Fx.Delay.AB` | on/off, A/B | 15.3 |
| `Fx.Delay.Dry`, `Wet`, `PreDelay` **E** | as reverb | 15.3 |
| `Fx.Delay.Feedback` **E** | 0..95 %, divided by the sum of the tap levels, so that it always dies away | 15.3 |
| `Fx.Delay.Tempo`, `TimeRatio`, `AutoFit` **E** | 30..300 BPM, 0.5..2, on/off | 15.3 |
| `Fx.Delay.Tap[0-7].On`, `Time`, `Gain`, `Pan`, `LPF`, `HPF` **E** | 0..2000 ms, -60..0 dB, -1..+1, 20..20000 Hz | 15.3 |
| `Fx.C5.On`, `Link`, `MakeUp`, `Gain` **E** | on/off, 0 = none / 1 = same value / 2 = same amount, on/off, -24..+24 dB | 15.4 |
| `Fx.C5.Cross[0-3]` **E** | 20..20000 Hz, kept in rising order | 15.4 |
| `Fx.C5.Band[0-4].On`, `GainIn`, `GainOut`, `Ratio`, `Threshold`, `Attack`, `Release`, `Knee` **E** | as `Comp.*` | 15.4 |
| `Fx.C5.Band[0-4].Limit`, `Speed`, `Solo`, `Mute` **E** | -40..0 dB, 0..10, on/off, on/off | 15.4 |

### Patch, Option, Recorder, VBAN, Command

| Parameter | Range | Step |
|---|---|---|
| `Patch.asio[n]` | 0 = none, ASIO input channel | 12.3 |
| `Patch.OutA2[c]`..`OutA5[c]` | 0 = none, ASIO output channel | 12.3 |
| `Patch.composite[c]` | 0 = bus channel, 1..34 = input channel (5 x 2, then 3 x 8). The manual says 22, which is the count of the smaller Banana. | 14.8 |
| `Patch.PostFaderComposite` | on/off | 14.8 |
| `Patch.insert[n]` | on/off, 34 channels | 15.6 |
| `Patch.PostFxInsert` | on/off | 15.6 |
| `Option.sr` | 44100, 48000, 88200, 96000, 176400, 192000 Hz | 11.10 |
| `Option.ASIOsr` | 0 = driver default, 1 = preferred | 12.2 |
| `Option.buffer.wasapi`, `Option.buffer.asio` | 32..2048 frames **E** (Potato: 128..2048) | 11.10, 12.2 |
| `Option.exclusive[device]` **E** | on/off | 11.3 |
| `Option.delay[bus]` | 0..500 ms | 11.10 |
| `Option.MonitorOnSEL`, `Option.SliderMode` | on/off, absolute/relative | 11.10 |
| `Option.LimTypeIn[i]`, `Option.LimTypeOut[i]` | 0 = fast, 1 = 5 ms look-ahead | 14.5 |
| `Option.OutLimiter` **E** | on/off | 14.5 |
| `Option.InternalFx` **E** | 0 = delay, 1 = C5 | 15.4 |
| `Recorder.record`, `play`, `replay`, `stop`, `pause`, `rew`, `ff` | trigger | 13.3, 13.5 |
| `Recorder.load`, `Recorder.goto` | file, hh:mm:ss | 13.5 |
| `Recorder.gain` | -60..+12 dB | 13.5 |
| `Recorder.A1`..`B3` (player to bus) | on/off | 13.5 |
| `Recorder.mode.Loop`, `mode.PlayOnLoad` | on/off | 13.5 |
| `Recorder.mode.MultiTrack` | on = one file per track, off = one mixed file. `mode.recbus` is not needed: arm the bus. | 13.3 |
| `Recorder.ArmStrip[i]`, `Recorder.ArmBus[i]` | on/off | 13.3 |
| `Recorder.FileType` | WAV, AIFF, BWF, MP3 | 13.1, 13.2 |
| `Recorder.bitResolution` | 16, 24, 32 (float) | 13.1 |
| `Recorder.Channel` | 1..8 | 13.1 |
| `Recorder.samplerate` | as `Option.sr` | 13.4 |
| `Recorder.kbps` | 32..320 | 13.2 |
| `Recorder.Prefix`, `Folder` **E**, `PreRecord` **E**, `StopAfter` **E** | text, path, seconds, hh:mm:ss | 13.4 |
| `vban.Enable` | on/off (default off) | 18.1 |
| `vban.instream[0-7].on`, `name`, `ip`, `port`, `quality`, `route` | port 6980, quality 0..4, route = strip 0..7 | 18.2 |
| `vban.outstream[0-7].*` | as above, route = bus 0..7, plus `sr` 11025..96000, `channel` 1..8, `bit` 16/24 | 18.2 |
| `Command.Load`, `Save`, `Reset`, `Restart`, `Show`, `Lock`, `Shutdown` | file or trigger | 11.1, 11.5, 17.2 |
| `Command.LoadStripEQ`, `SaveStripEQ`, `LoadBusEQ`, `SaveBusEQ` | file | 14.8 |
| `Command.Preset[0-63].Store`, `.Recall`, `Command.RecallPreset` | name | 17.1 |
| `Command.Button[0-79].State`, `StateOnly`, `Trigger`, `Color` | on/off, 0..8 | 17.4 |
| `System.Execute`, `KeyDown`, `KeyUp`, `KeyPress`, `SendMidi`, `SetFocus` | script actions | 17.5 |

Not planned (rare extras, or no meaning here): `vban.outstream[i].v*` (screen sharing), `System.DMX*`, `Option.buffer.mme`, `Option.buffer.ks`, `Option.mode.swift`, `device.mme`, `device.ks`, `Strip[i].Audibility` (Voicemeeter 1 only).
