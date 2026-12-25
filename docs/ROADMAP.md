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

### M9: Run without admin (after install)
Goal: one elevated install, then no UAC prompts for anything a user does every day. Installing the kernel driver and turning on test mode stay admin-only; Windows has no user-mode way to create an audio endpoint. Design: a LocalSystem service `EcholineSvc` (`echoline service`, the same signed `echoline.exe`; **not** `Echoline`, which is the driver's kernel service) owns every change; the CLI and GUI ask it over a named pipe.

Rules:
- **The pipe never loads a driver.** `install-driver` / `uninstall-driver` are not pipe verbs; they stay admin-only for the installer. The pipe accepts no file paths at all.
- **Updates:** the client only says "update to version X". The service downloads, checks SHA-256 and the certificate pin (`Updates`/`Authenticode`, unchanged), and runs the installer itself.
- **The service trusts nothing from the client:** validate with `CableConfig`, look cables up again by ID (never use a `CableInfo` the client sent), cap the cable count (e.g. 32) so a user can't create devnodes without limit.
- **One request at a time.** `CableManager.LastWarning` is static, so the service serializes requests and returns `NeedsReboot` and the warning in each response.
- **Who may manage cables:** any signed-in (interactive) user, no special group (user's choice, 2026-12-13).
- **Pipe ACL:** SYSTEM and Administrators full access, INTERACTIVE read/write, NETWORK denied; created with `FirstPipeInstance` so no other process can squat on the name.

Steps (one at a time, diff summary after each):
1. **VM spike** (decides the rest): run `CableManager` add/set/remove as SYSTEM (scheduled task) and check that `EndpointFormat.Sync` (undocumented `IPolicyConfig`) works from session 0. Also try Sync as a standard user. If it fails as SYSTEM, the client runs Sync itself after the service replies.
   **Done 2026-12-13 (`tools\service-spike-in-vm.ps1`, PASS):** as SYSTEM in session 0, add / set / rename / restart / remove all work, `EndpointFormat.Sync` sets Windows' device format (96 kHz 24-in-32 6 ch, then 44.1 kHz 16-bit), and loopbacks stay bit-exact. A standard user can also call `IPolicyConfig::SetDeviceFormat` (it fixed a stale 44.1 kHz format on a 48 kHz cable). Decision: Sync stays inside the service; no client-side fallback needed. VM note: the VM gives standard users no batch logon right, so the script grants it to its temporary account only and removes it afterwards.
2. **Core protocol:** JSON-line request/response types and a dispatcher in `Echoline.Core` (list, add, remove, rename, set, restart, enable/disable, update). xunit tests for parsing, validation, the cable cap and rejecting unknown verbs or paths.
   **Done 2026-12-13:** `Echoline.Core\Service\ServiceProtocol.cs` (pipe name `Echoline`, one JSON line per request and response, 64 KiB cap, unknown fields are errors, protocol version 1, plus a `version` verb so a client can detect an old service) and `ServiceDispatcher.cs` (`ICableOps` with `CableManagerOps` as the real one; one request at a time; 32-cable cap; `update` takes only a version and throws "not available yet" until step 6). The CLI's set-merge rule moved to `CableConfig.WithFormat`, and `CableConfig.Validate()` checks a whole config. 26 new tests (102 in total) pass.
3. **Service host:** `echoline service` (ServiceBase), the pipe server with the ACL above, and logging to the Event Log. No new exe, so `Updates.SignedFiles` and `make-release.ps1` signing stay as they are.
   **Done 2026-12-13:** `Echoline.Core\Service\PipeServer.cs` (pipe server: 4 instances, `FirstPipeInstance`, the ACL above, a 10 s limit for the request, 64 KiB cap; logs each request with the caller's account and PID, read from the client process; `ServiceClient` for steps 4-5) and `echoline-cli\EcholineService.cs` (`echoline service` under the service manager, `echoline service --console` in an admin window; Event Log source `Echoline` in Application). 13 new tests (115 in total). VM: `tools\service-in-vm.ps1` registers the service temporarily and passes (add/set with format sync, rename, restart, disable/enable, refusals, Event Log, a second server refused, stop). Lesson: the first run named the service `Echoline`, clashed with the driver's kernel service and marked it for deletion; a VM reboot brought the driver service back (PnP re-registered it), and the script now refuses to run unless `Echoline` is still the kernel driver.
4. **CLI:** non-admin callers go through the pipe instead of failing the `IsAdmin()` check (`Program.cs`); admin callers keep calling `CableManager` directly. A hidden `--via-service` flag forces the pipe so tests can exercise it.
   **Done 2026-12-13:** `echoline-cli\ServiceCommands.cs`. From a non-elevated prompt, add/remove/rename/set/restart go through the service with the same messages and exit codes (0, 1, 3); `list` and `status` stay direct; `install-driver`/`uninstall-driver` still need an admin prompt and refuse `--via-service`. Service not running: exit 1 with what to do. 22 new tests (137 in total, including a real pipe round trip to a dispatcher). `tools\service-in-vm.ps1` now also runs the CLI with `--via-service` (add, set with loopback, rename, restart, list, errors, service stopped): passes.
5. **GUI:** the mutating calls in `MainWindow.xaml.cs` (Add, Change, Restart, SetEnabled, Remove) go through a pipe client; `List` and the meters stay direct (no admin needed). A clear message when the service isn't running.
   **Done 2026-12-13:** `Echoline.Core\Service\CableChanges.cs` (`ICableChanges`: `DirectChanges` when elevated, `ViaServiceChanges` otherwise; failures are `CableException`s with a message for the user). `MainWindow` makes add, settings, restart, on/off and remove through it; the list, meters and app scan stay direct. `set` may now carry a new name too, so the settings dialog is one change and one restart. `EcholineManager.exe --via-service` forces the service path. 10 new tests (147 in total). VM: `service-in-vm.ps1` checks the dialog's combined rename + format change through the service (passes). Not yet clicked through in the VM: the GUI still runs elevated until step 7; step 9 covers it as a standard user.
6. **Updater into the service:** `Install.ps1` gets a non-interactive mode; the service starts it detached (so it survives the service being stopped), and `Install.ps1` stops the service before replacing files and starts it after.
   **Done 2026-12-13:** `Echoline.Core\Service\ServiceUpdater.cs`. For `update <version>` the service checks that it is GitHub's latest release and newer than itself, downloads into `Program Files\Echoline\update\`, checks the SHA-256 and the certificate pin against its own `echoline.exe` (`Updates.ExtractAndVerify`, unchanged), writes `run-update.ps1` next to the package and starts it with the full `powershell.exe` path. That script runs `Install.ps1 -Unattended` with a transcript (`install.log`) and writes `done.txt` (`ok`, `reboot` or `failed: ...`). `Install.ps1 -Unattended` never asks, stops if test mode is off, never opens the app, and stops `EcholineSvc` before copying files and starts it again at the end. The GUI, when not elevated, sends only the version, starts a hidden waiter that opens the new app once `done.txt` appears, and quits; at the next start it shows a failed result. The service cleans old packages at start. An elevated GUI keeps the old in-process updater. 9 new tests (156 in total; the run script is run for real against stand-in installers). VM: an unsigned dev service refuses updates with the release-page message (passes). Not yet tested end to end: a real signed update through the service needs a newer signed GitHub release; step 8/9 tests the unattended install itself in the VM.
7. **Manifest:** `app.manifest` changes to `asInvoker`. This must come after step 6: the update folder in Program Files is admin-only.
   **Done 2026-12-13:** `app.manifest` is `asInvoker` (checked in the published exe); the `NoAdminManifest` build switch is gone. A normal copy started while a "Run as administrator" copy is open shows a message instead of crashing on the single-instance mutex. A non-elevated GUI no longer tries to clean the admin-only update folder. `app.manifest` is one of the four files kept read-only on disk; the user allowed clearing the flag for this edit, and it was set again afterwards.
8. **Installer:** `Install.ps1` registers the service (auto start, restart on failure, rerun repairs); `Uninstall.ps1` stops and deletes it first.
   **Done 2026-12-13:** `Install.ps1` step 7 creates `EcholineSvc` with `New-Service` (quoted path `"C:\Program Files\Echoline\echoline.exe" service`, automatic, LocalSystem), or repairs an existing one through `Win32_Service.Change`; `sc failure` restarts it after 5 s, 10 s, 60 s; then starts it. `Uninstall.ps1` stops and deletes it before anything else. VM: `tools\installer-in-vm.ps1` builds a release into `out\m9-release` (never over `out\Echoline-<version>`), installs it, checks the service (state, start type, account, quoted path, failure actions, pipe, CLI through it, loopback), repairs a stopped manual service by rerunning the installer, runs the service's real `run-update.ps1` as SYSTEM from the update folder while the service runs (`done.txt` = ok, service back up, cable still works), uninstalls with `-KeepTestMode`, and restores the VM's usual one-cable setup: all pass.
9. **VM check as a real standard user:** `manager-in-vm.ps1` runs elevated over PowerShell Direct, so it would pass without ever using the pipe. Add a standard-user account to the VM (or use `--via-service`) and run every command, the GUI actions and an update. Also check that a non-interactive or network logon is refused.
   **Done 2026-12-13 (`tools\standarduser-in-vm.ps1`, PASS):** a temporary standard user signed in to the VM console (medium integrity, INTERACTIVE, not an admin). As that user, with the installed release: `echoline` list/add (96 kHz)/set/rename/restart/remove went through the service with bit-exact loopbacks and Windows' format matching; a bad value and `install-driver` were refused; the Event Log named the user; the same user from a batch logon was refused by the pipe; `EcholineManager.exe` started with no UAC prompt, showed the cable, and its Restart button (clicked through UI Automation) restarted the cable through the service. Everything was put back (user, autologon, sign-in policies, uninstall, the VM's one-cable setup). Lessons: `Restart-VM -Force` is a hard reset and lost both the autologon settings and freshly installed files (zeros), so the script restarts Windows from inside the guest; the VM's "Windows Hello only" setting (`DevicePasswordLessBuildVersion` 2) and the new-account privacy screen block autologon, so the script turns both off for the test and restores them.

**M9 done (2026-12-13).** One elevated install (driver, test mode, service); after that a standard user changes cables, uses the GUI and installs updates without admin. The in-app update from 1.2.0 to the published 1.2.1 passes as a standard user (2026-12-25, `standarduser-in-vm.ps1 -Release out\Echoline-1.2.0 -UpdateTo 1.2.1`). Open: Secure Boot still has to be off until the driver is Microsoft-signed (OSSign).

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
