# Plan: M12, ASIO

Detailed plan for M12 of [ROADMAP-MIXER.md](ROADMAP-MIXER.md). Approved by the user on 2026-12-27.

**Goal:** the mixer plays through an ASIO device as A1, connects strips and buses to its channels, and appears in DAWs as three virtual devices.

**Not in M12:** 32-bit DAWs, sample-rate conversion per DAW, ASIO on any bus other than A1, external effects (M15.5), the insert driver (M15.6).

## Status

| Part | State |
|---|---|
| 1. Licence and definitions | Done 2026-12-27. Trademark line is in `ChannelPanel.xaml`, the About page, `NOTICE.md` and `README.md` (checked 2027-01-02). The ASIO Compatible Logo asset is still missing from the repo (not GPL; copy the unaltered logo from the official SDK before release). |
| 2. ASIO device as A1 | Steps 1-8 done and tested without a real device: rate kept, channel formats, buffer size, block clock (`io/src/asio/`), direct channel I/O (`engine/src/graph.rs`), callback slots and session (`io/src/asio/session.rs`), COM STA thread and supervision (`io/src/asio/win.rs`, `engine/src/asio.rs`), commands/settings/crash marker (`config.rs`, `core.rs`, `devices.rs`, `requests.rs`), app UI (`ChannelPanel`, `MixerModel`, `MainWindow`) |
| 3. ASIO patch | Implemented. The engine test checks 64 channels, format conversion, sums and fades. Manager tests cover the controls. |
| 4. Virtual devices | Implemented. The x64 DLL test host checks 100 cycles, 4,096 exact loopback frames and a declined clock reset. A separate mixer test covers 12 client slots, routing, measured delay, excess clients, format changes and stalled-client recovery. |
| 5. Installer and DAW | Build, signing, updater, registration and VM checks added. Signed installation, live DAW upgrade, standard-user activation and the one-hour DAW test still require validation. |
| 2.9. Hardware | Realtek and an external A1 device still need a physical test. |

### Virtual device checks

Run `./tools/build-engine.ps1` with the mixer closed. The test host loads the DLL by path and exercises the class factory without changing the registry. It runs 100 host lifecycles with silence, then opens a shared page, returns coded frames through a real callback and rejects a requested reset. The 12-client test uses separate named mappings within one process. Running twelve independent host processes remains a release check.

The driver follows the mixer rate. Each device accepts four simultaneous clients. Virtual 1, 2 and 3 feed strips 6, 7 and 8. Route a strip to B1, B2 or B3 to feed the corresponding DAW input. Keep that return path muted during loopback unless the host's monitoring is off. With the mixer closed, the DAW receives silence and checks for the mixer periodically. The mixer header shows the client count and late blocks. Hover for process IDs, period and round-trip delay.

**Clock-thread exception for M12.4.3.** After all pieces of a hardware or internal clock block have been processed, `Virtual::finish` may call Windows `SetEvent` once per ready client, at most 12 calls. The graph owns the prepared handles. Each call signals an auto-reset event without waiting for the client. Mixing, DSP, and ring copies use only preallocated memory and atomics. Device discovery, mapping, timeout handling and UI status stay off the clock thread.

**Licence position (2027-01-02).** The virtual ASIO drivers (`engine/crates/asio-driver`, `engine/crates/asio-link`) and the ASIO host support stay under GPL-3.0 with no linking exception; no Steinberg SDK source is redistributed, only derived interface definitions and the SDK licence text (`NOTICE.md`). The ASIO name and ASIO Compatible Logo are trademarks of Steinberg and not GPL. Before distributing a release: copy the unaltered ASIO Compatible Logo from the SDK into the ASIO dialog/about/README assets (kept apart from GPL files, per the SDK guidelines) and keep the trademark line wherever ASIO is named. If a linking exception is ever wanted for closed-source hosts, it needs the user's explicit decision and a separate licence note.

**Release checks still open.** Use the test VM for signed install, repair, update and uninstall with a loaded DLL. The installer test verifies registry entries and signatures. The standard-user test activates the three COM classes. Confirm the DAW keeps its callback clock when the engine exits, reconnects after restart, and requests a reset when the rate changes. Run the one-hour 128-frame test in a registered test environment, record both the DAW and A1 periods, rate, measured delay and late count. Add the SDK's unaltered ASIO Compatible Logo asset before distributing a release.

## Decisions

| Topic | Choice | Other options |
|---|---|---|
| Licence | The SDK's GPLv3 option. Our own Rust definitions, marked as derived from the SDK. | `asio-sys` / `cpal`: host only, download the SDK during the build. SDK headers with bindgen: need LLVM. |
| Where vendor drivers run | Inside the engine. After a crash, that driver is not opened again until the user chooses it. | A helper process: safer, but more work and perhaps more delay |
| ASIO devices | One at a time, on A1 only. Strips and A2-A5 use its channels through the patch. | The roadmap's `Device.asio` for strips and all A buses: needs several master clocks or resamplers |
| Device names | "Echoline Virtual 1", "2", "3" | A name with "ASIO": the SDK's README forbids it, its Usage Guidelines (section 6) allow "X for ASIO" with the logo beside it |
| DAW sample rate | Must be A1's rate | Conversion per DAW, perhaps later |
| Engine not running | The DAW stays open with silence and connects when the engine starts | Refuse to open; start the engine from the DAW |
| Test DAW | REAPER, unless the user has another one | |

## Part 1: licence and definitions
1. Read the official SDK 2.3.5 (`ASIO-SDK_2.3.5_2026-12-10.zip`, SHA-256 `ef5c3d2d6ce0ee83adfd90dad9fc1c77a7e0e82e46218312ff610919503d8da6`). **Result:** its own licence or GPL version 3, our choice. Where we use the name ASIO, the Usage Guidelines ask for: the ® sign on first use, the line "ASIO is a registered trademark of Steinberg Media Technologies GmbH.", and the unaltered ASIO Compatible Logo on web pages, in documents, and in each dialog that turns ASIO on. The logo files are not GPL as far as we know: keep them apart and say so.
2. Write the notices: `NOTICE.md` (done), the About page (step 2.8), README and release page (part 5). Never copy `combase.*`, `dllentry.cpp` or `wxdebug.h` (Microsoft, no licence found).
3. New crate `engine/crates/asio-abi` (GPL-3.0-only): interface table, structures, constants. Tests: every size and offset, and the order of the methods, compared once with a C++ program built from the SDK headers. No build script may download anything.

## Part 2: ASIO device as A1

```
"Echoline ASIO" thread            clock thread                  driver's own thread
load, init, createBuffers ─ready─► set_clock, lend the graph
start ◄────────────────────────────┘                            bufferSwitch:
messages, control panel           watches the callbacks           take the graph, mix, give it back
stop, release                     stalled: take the graph back,   outputReady
                                  run the internal clock
```

1. **Keep A1's rate and block when A1 fails** (`engine/src/core.rs`), so that other devices and DAWs do not restart twice.
2. Sample formats per channel (`io/src/format.rs`): Int16, Int24, Int32, Float32, Float64. Tests: round trip, clipping, NaN.
3. Buffer size choice and a smooth block time. Tests: all granularity cases, ±200 ppm, late and missed blocks.
4. `Graph` reads and writes a device's channels directly, without a link. Tests: sample-exact, no allocation, old graph test unchanged.
5. Session with a fake driver. All four host callbacks lack a context pointer, so each needs its own version per slot. Tests: callback before `start` returns, during `stop`, re-entry, reset from the audio thread, panic gives silence.
6. Driver thread (single-threaded COM, with a message loop) and supervision. Tests: rate change, callbacks stop, driver returns, `stop` hangs, control panel blocks.
7. Commands, settings and the marker file for a driver that crashed. No automatic restart loop.
8. App: ASIO devices on A1, buffer list, rate list, driver settings button.
9. With the user: Realtek ASIO, then a real interface if there is one.

## Part 3: patch
1. `Patch.asio[]` and `Patch.OutA2[]`..`OutA5[]`, up to 64 channels in and out. A change fades out and in. Tests: 64 channels, mixed formats, two buses on one channel.
2. `Patch.OutA1[]`, so that A1 can use other outputs than 1-8. This is new in the parameter table.
3. App: pickers for strips and buses.

**Note:** an older engine rejects a settings file with unknown parameters and starts with defaults.

## Part 4: virtual driver

A normal DLL that each DAW loads (`engine/crates/asio-driver`). It is not a kernel driver.

| Device | DAW output goes to | DAW input comes from |
|---|---|---|
| Echoline Virtual 1 | Strip[5] | B1 |
| Echoline Virtual 2 | Strip[6] | B2 |
| Echoline Virtual 3 | Strip[7] | B3 |

Each DAW gets its own shared memory and event. The engine never waits for a DAW.

1. **Simulation first** (`engine/crates/asio-link`). The first delay formula failed the review: with unequal block sizes it loses blocks at 68-94% DAW load. Inputs: block sizes, uneven A1 blocks, DAW load. Pass: no lost or repeated frame at a stated load, and a constant delay.
2. DLL with silence, plus our own test host. Test: 100 full life cycles.
3. One point "after the whole block" that works for WASAPI, ASIO and the internal clock. It wakes the DAWs. This needs a written exception to the real-time rule "no system call".
4. One program on device 1. Test: coded signal out and back, sample-exact, measured delay.
5. Four programs on three devices. Test: 12 programs, right sums, the fifth refused.
6. Failures: DAW killed or frozen, engine restarted, rate **or block** changed, NaN input, engine block over 2048 frames.
7. App: connected programs, delay, late blocks. B1-B3 are silent until a strip is sent to them; the app must say so.

## Part 5: installer and DAW test
1. The DLL gets a file name with its version, so that an open DAW does not block an update.
2. `Install.ps1` checks the DLL's signature before it registers it. Add the DLL to `make-release.ps1`, `build-engine.ps1`, `Updates.SignedFiles` and CI.
3. `Uninstall.ps1` removes the ASIO registry keys first and continues if a DAW holds the DLL. It never closes a DAW.
4. VM: install, update and uninstall with the DLL in use, as a standard user.
5. The user's PC: REAPER, 1 hour, no late block at 128 frames. Registering the DLL on this PC needs the user's OK.

## Before we start the parts that need them
- The engine fixes of 2026-12-27 (`position.rs`, `link.rs`, `wasapi.rs`, `devices.rs`) must be committed before part 2, step 6. M12 changes `devices.rs` too.
- The M11 gate is open: real devices and the 1-hour run.
- Linking exception: not granted (2027-01-02). The virtual ASIO DLLs are GPL-3.0 like the rest of Echoline; see "Licence position" above and `NOTICE.md`. Revisit only with the user's decision before release.
