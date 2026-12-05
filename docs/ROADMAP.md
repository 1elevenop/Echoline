# Plan & Roadmap: Virtual Audio Cable (WaveRT, multi-cable, with manager app)

## Context
The project folder held only a one-line `CLAUDE.md`. The original blueprint ([blueprint-v0.md](blueprint-v0.md)) describes forking Microsoft's `audio/simpleaudiosample` into a loopback cable: CABLE Input (render) carries audio to CABLE Output (capture), with silence when idle.

The user asked for:
- A better design with **near-zero delay and no audio loss**.
- A **roadmap**.
- **As many cables as wanted**, created and managed by **our own software**.
- **No Antigravity (`agy`)** anywhere in this project. That overrides the global CLAUDE.md for this repo.

Environment, checked read-only:
- git is on PATH. There is a VS 2022 folder.
- **The WDK is not installed** (there is no `km` include folder). Driver code can be written here, but it has to be compiled after the WDK is installed. Installing and testing happen on a Windows 11 VM.

---

## Key design decisions (improvements over the blueprint)

### 1. One clock per cable, moved in lock-step (no drift means no loss)
The blueprint uses separate per-stream timers and a FIFO. Those can drift apart, which causes clicks and dropouts and lets latency grow. Instead:
- Each cable has one **cable clock**: `cableFrame = (QPC_now − epoch) × 48000 / QPC_freq`. Render and capture positions both come from it, so their rates are identical by construction and there is nothing to resample.
- One function, `Cable::Advance(now)`, runs under the cable's spinlock whenever **any** stream on that cable updates its position (the timer DPC or a `GetPosition` call). In one step it:
  1. Copies render DMA bytes for cable frames `[lastRender, now)` into the ring.
  2. Copies ring bytes for `[lastCapture − L, now − L)` into the capture DMA buffer.
  Because the render push and the capture pull always use the same `now`, the driver adds no buffering beyond a configurable safety margin `L`. `L` defaults to 0 frames; it can be raised to about 1 ms if testing shows the render engine writing late.

### 2. A time-indexed ring instead of a FIFO
- The ring is indexed by absolute cable frame (`frame mod N`). It holds N = 1 s of frames as headroom, but latency doesn't depend on its size.
- The ring is split into 1 ms **chunks**, each tagged with the absolute chunk number that last wrote it. A reader whose tag doesn't match gets **zeros**. That gives:
  - Silence when nothing is playing, with no stale replay after stop/start or wrap-around, and no `Reset()` race.
  - Capture that starts mid-playback joins at "now" with no backlog.
  - Overrun is impossible to notice: old data simply ages out.
- Lengths are always whole frames, so channels never swap. The ring code is pure C with no kernel calls in its core logic, so it can also be unit-tested in user mode.

### 3. What latency to promise
True zero isn't possible in Windows shared mode. Each side's audio engine buffers about one period.
- **Default (10 ms periods):** about 20 ms end to end, with roughly 0 ms added by the driver.
- **Low-latency milestone (M7):** packet-size constraints plus IAudioClient3 small periods bring this down to about 3–6 ms.
- **Loss:** the only remaining cause is CPU starvation of the audio engine itself. The driver counts these glitches and exposes the counters so they can be measured.

### 4. Multiple cables: one root devnode per cable
- Each cable is its own root-enumerated device instance of the same driver (hardware ID `ROOT\VirtualAudioCable`). That gives each cable its own adapter, ring and clock, and one cable's problems stay isolated from the others.
- This needs no runtime subdevice juggling inside a single devnode, which is fragile in PortCls.
- Per-cable config lives in the devnode's `Device Parameters` registry key: `CableName`, `SampleRate`, `BitsPerSample`, `Channels`, `SafetyFrames`. The driver reads it at `StartDevice`.
- The driver writes endpoint friendly names "<Name> Input" and "<Name> Output" to each subdevice's interface key (`IoOpenDeviceInterfaceRegistryKey` → `FriendlyName`) before registration, so the names come from config rather than being hard-coded in the INF.

### 5. Manager software
- A user-mode **`echoline` core library**, with a **CLI** first and a **GUI** built on top.
- Implemented in C# .NET 8 using P/Invoke to SetupAPI and CfgMgr32. This is the recommended choice; it can be revisited at M4.
- **Create:** `SetupDiCreateDeviceInfo` → `DIF_REGISTERDEVICE` → `UpdateDriverForPlugAndPlayDevices`, which is what `devcon install` does, then write the config.
- **Remove:** `DIF_REMOVE`.
- **Rename / set format:** write the config, then restart the devnode with `CM_Disable_DevNode` / `CM_Enable_DevNode`.
- **Status and meters:** a custom KS property set on the filter (peak levels, glitch counters, fill), read through `IOCTL_KS_PROPERTY`.
- The app requires admin (elevation manifest).

---

## Roadmap

### M0: Project setup
1. Rewrite `CLAUDE.md` (contents below).
2. `git init`. Sparse-checkout `audio/simpleaudiosample` into `driver/` and commit it unchanged first. Record the upstream commit hash.
3. User: install the WDK 10.0.26100 plus its VS extension, and set up a Win11 test VM with test signing enabled.
4. Map the blueprint's names to the real files. `IAdapterCommon` and `CAdapterCommon` may be in `Inc\common.h` and `Main\common.cpp`. Find how a stream reaches its adapter, and where `ReadBytes`, `WriteBytes`, `ToneGenerator`, `SaveData` and the timer live. Put the file map in `CLAUDE.md`.

### M1: One working cable (fixed 48 kHz / 16-bit / stereo)
- `driver/Source/Inc/CableRing.h` (+ `.cpp`): the time-indexed chunk-tagged ring.
  - Memory comes from `ExAllocatePool2(POOL_FLAG_NON_PAGED)` and is guarded by a `KSPIN_LOCK`.
  - It has `Initialize`/`Cleanup`, with `Cleanup` safe to call twice.
- `CCable` in the adapter: the ring, the epoch, per-stream bookkeeping, `Advance(now)` and glitch counters. Exposed through `IAdapterCommon::GetCable()`, which is pure virtual.
- `speakerwavtable.h` and `micarraywavtable.h`: lock both to 48000/16/2 with min = max. Remove 4-channel capture and the extra rates. Set the default/mix format to match.
- `minwavertstream.cpp`:
  - Remove the tone generator and `SaveData`, so there is no disk I/O.
  - On `KSSTATE_RUN` the stream registers with the cable; on `STOP` it unregisters.
  - The position-update path calls `cable->Advance()`, which handles DMA wrap with two-piece copies.
- INF: set the hardware ID to `ROOT\VirtualAudioCable` and the description to "Virtual Audio Cable (WDM)". The default names are "CABLE Input" / "CABLE Output".

### M2: Hardening (gate: zero glitches, zero BSODs)
- A user-mode unit-test project for the ring: wrap, chunk tags, partial frames, a start mid-stream, and a long-run check that there's no drift.
- WPP tracing for state changes and glitches.
- Testing on the VM:
  - Driver Verifier.
  - A sine loopback in Audacity, with the null-test captured audio against the source.
  - Start/stop × 100, sleep and hibernate, disable/enable, and `devcon remove` while streaming.
- Measure latency with a click-loopback test.

### M3: Multiple cables
- The driver reads per-instance config: name, format and safety margin.
- It writes per-instance `FriendlyName`s.
- Format tables are filtered at runtime to the configured format.
- Verify 3 or more cables run at the same time without interfering with each other.

### M4: `echoline` CLI
- `echoline list | add <name> [--rate --bits --ch] | remove <name> | rename | set | restart`.
- Built on the core library, with an elevation check. Gives scripted tests on the VM.

### M5: GUI manager
- A cable list with add/remove/rename/format controls and live level meters plus glitch counters, read through the KS property.
- A tray icon.

### M6: More formats
- 44.1, 96 and 192 kHz. 24-bit and 32-bit float. Up to 8 channels.
- Both endpoints of a cable always share one format, so the ring does no conversion.

### M7: Low latency
- Packet mode (`IMiniportWaveRTStreamNotification` / packet interfaces).
- `KSAUDIO_PACKETSIZE_CONSTRAINTS2` so IAudioClient3 can use small periods.
- Measure against the 3–6 ms target.

### M8: Packaging
- An installer (driver package plus app).
- Production signing through an EV certificate and Partner Center attestation. This needs action from the user.

---

## CLAUDE.md contents (Step M0.1)
- **Goal:** each cable's Input forwards to its Output with near-zero latency and no loss. Many cables, managed by the `echoline` app.
- **No agy/Antigravity** in this project. This overrides the global instruction. Use Claude subagents only.
- **Layout:**
  - `driver/`: the forked simpleaudiosample. Record the upstream commit.
  - `manager/`: the core library, CLI and GUI.
  - `tests/`.
- **Locked v1 format:** 48 kHz / 16-bit / stereo. That is 192,000 B/s, 4 B per frame and 1,920 B per 10 ms. Both endpoints of a cable are identical.
- **Core design rules:**
  - One QPC-derived clock per cable.
  - `Advance(now)` moves render and capture in lock-step.
  - The ring is time-indexed with chunk tags, and an invalid chunk reads as zeros.
  - Never use separate FIFOs or per-stream clocks.
- **Kernel rules (never violate):**
  - No STL, exceptions, RTTI or global new/delete. Use the sample's tagged pool `new`.
  - The audio path uses non-paged memory from `ExAllocatePool2`.
  - Only spinlocks in DPC paths.
  - Free all memory with `ExFreePoolWithTag`.
  - Keep SAL annotations.
  - Handle DMA wrap and whole frames.
- **Workflow:**
  - Read the real file before editing, and adapt to the repo's actual symbol names.
  - One milestone step at a time, with a diff summary.
  - The user builds and tests on the VM. Never run install, bcdedit or devcon on the host.
- **The roadmap (M0–M8) and the file map** (added after M0.4).

## Verification
- **Here, every step:**
  - Review the diff against the kernel rules.
  - Grep the audio path for paged allocation, `std::` and blocking calls.
  - Check the `.vcxproj` file lists.
  - Run the ring unit tests from M2 onward, if the VS C++ toolchain is available.
- **On the VM (the user):**
  - Build `Debug|x64`.
  - Run `bcdedit /set testsigning on` and reboot.
  - Run `devcon install` (from M4 on, `echoline add`).
  - Check Device Manager for a clean device and `mmsys.cpl` for the endpoints.
  - Do the Audacity sine loopback. Pass means no dropouts or clicks and silence on stop.
  - Run the M2 stress list with Driver Verifier on.
  - From M3 on, run several cables at once.
