# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

# Echoline: virtual audio cables (Windows 11 x64, WaveRT kernel driver)

## Commands (host, PowerShell from the repo root)
| Task | Command |
|---|---|
| Build driver | `.\build.ps1` (Debug) or `.\build.ps1 -Configuration Release`. Package: `driver\x64\<Config>\package\` |
| Code Analysis build | the MSBuild line from `build.ps1` plus `/p:RunCodeAnalysis=true` |
| Ring unit test | VS x64 prompt, in `tests\`: `cl /nologo /W4 /WX /I..\driver\Source\Inc ring_test.c` then `ring_test.exe` |
| Clock simulation | in `tests\`: `cl /nologo /W4 /WX /O2 /I..\driver\Source\Inc cable_sim_test.c` then `cable_sim_test.exe [minutes] [rate] [frameBytes] [...]` |
| Manager build + tests | `.\tools\build-manager.ps1` (xunit tests, then publishes `out\tools\echoline.exe` and `EcholineManager.exe`) |
| One manager test | `dotnet test manager\Echoline.Tests --filter "FullyQualifiedName~MeterBallisticsTests"` |
| Manager on Linux | Microsoft's .NET 8 SDK (Ubuntu's has no WPF): `dotnet build Echoline.Gui -p:EnableWindowsTargeting=true` compiles the app; the mixer tests run too (`--filter "FullyQualifiedName~Mix"`) |
| Screenshots | `EcholineManager.exe --preview --shot <folder>`; CI artifact `echoline-screenshots` |
| VM tester | `.\tools\build-tester.ps1` (builds `echoline_test.exe` from `tests\vm\echoline_test.cpp`) |
| VM bundle | `.\tools\make-vm-bundle.ps1 [-Configuration Debug] [-NoBuild]`, then `.\tools\copy-bundle-to-vm.ps1` |
| Release installer | `.\tools\make-release.ps1 [-NoBuild]` → `out\Echoline-1.0.0\` + zip |
| Engine: checks, tests, build | `.\tools\build-engine.ps1`, or in `engine/` (Linux too): `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace --release` |
| Engine: check the Windows code on Linux | in `engine/`: `cargo clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings` (after `rustup target add x86_64-pc-windows-msvc`) |
| Engine on a real device | in `engine/` on Windows: `ECHOLINE_SOUND_TEST=1`, then `cargo test -p echoline-engine --test program sound -- --nocapture` |
| Engine speed | in `engine/`: `cargo run --release --example bench [seconds]` |
| App speed | `.\tools\perf-baseline.ps1 [-Exe old.exe,new.exe] [-Preview] [-Compare old.json]` (start time, CPU, memory; no admin), `.\tools\perf-in-vm.ps1` (same, 4 real cables in the VM) |
| All PC checks without a person | `.\tools\pc-checks.ps1 [-OnlyVM\|-NoVM]` (elevated): builds, app speed, engine on the real device, VM latency and app speed. Report: `out\pc-report\summary.txt` |
| VM tests (host drives the VM) | `tools\test-in-vm.ps1 -Exclusive`, `stress-in-vm.ps1 -Verifier`, `engine-in-vm.ps1 [-Seconds N]` (M11: a sound through the mixer engine and two cables), `latency-in-vm.ps1 [-PeriodMs X]`, `formats-in-vm.ps1`, `multicable-in-vm.ps1 -Count N`, `manager-in-vm.ps1`, `service-spike-in-vm.ps1` (M9: cable work as SYSTEM and as a standard user), `service-in-vm.ps1` (M9: the EcholineSvc service over its pipe), `installer-in-vm.ps1` (M9: release install, service registration and repair, unattended update as SYSTEM, uninstall, then restores the VM), `standarduser-in-vm.ps1` (M9: everything as a real signed-in standard user, GUI via UI Automation, then restores the VM; `-Release out\Echoline-<old> -UpdateTo <new>` first updates the old release in the app, `<new>` must be GitHub's latest), `upgrade-in-vm.ps1 [-From out\Echoline-<old>] [-To out\Echoline-<new>]` (installs the old release, upgrades, checks cables/service, then restores the VM), `trace-in-vm.ps1`, `get-crash-dump.ps1` |


## Goal
Each cable has an **Input** endpoint (render) and an **Output** endpoint (capture). Everything played into Input comes out of Output with near-zero added latency and no audio loss. Output gives digital silence (zeros) when nothing is playing. You can run as many cables as you want, created and managed by our own `echoline` app.

Full design and milestones: [docs/ROADMAP.md](docs/ROADMAP.md). The mixer (M10-M19, Rust engine): [docs/ROADMAP-MIXER.md](docs/ROADMAP-MIXER.md). The original blueprint, superseded where they differ: [docs/blueprint-v0.md](docs/blueprint-v0.md).

## Hard project rules
- Four files are kept **read-only on disk** on purpose: `manager\Echoline.Core\CableManager.cs`, `EndpointFormat.cs`, `Native.cs` and `manager\Echoline.Gui\app.manifest`. Ask the user before clearing the flag, and set it again after the edit.
- **Do not use agy / Antigravity in this project.** This overrides the global CLAUDE.md. Use Claude subagents only.
- The driver **builds on this host** with `.\build.ps1` (see Build setup). **Installing and testing happen only on the Windows 11 VM.** Never run `devcon`, `pnputil`, `bcdedit` or driver installs on the host.
- Work one milestone step at a time and give a short diff summary after each step.
- Read the real file before editing. If a symbol, file or macro differs from the docs, follow the repo and update this file.

## Layout
- `driver/`: fork of `microsoft/Windows-driver-samples/audio/simpleaudiosample` (upstream commit recorded in the File map below). Solution `SimpleAudioSample.sln`, `x64` (Debug for the VM, Release for packaging).
- `manager/`: `Echoline.sln` (C# .NET 8): `Echoline.Core` (P/Invoke SetupAPI/newdev/CfgMgr32, KS properties; `Mixer/`: engine client and the page's logic `MixerModel`), `echoline-cli`, `Echoline.Gui` (WPF; `Mixer/` = the mixer page, shown only when `echoline-engine.exe` is next to the app), `Echoline.Tests` (xunit).
- `engine/`: Rust workspace of the mixer. `crates/dsp` (EQ, dynamics, matrices, delay), `mixer` (parameter table `params.rs`, `State`, `Controller`/`Mixer`), `io` (`wasapi`, `format`, `link`: two device clocks; `asio`: M12, in work), `asio-abi` (the ASIO driver interface, derived from the Steinberg SDK under GPLv3; no build may download the SDK, and none of its files is in the repo except the license text), `engine` (the program `echoline-engine.exe`: `graph` = what the clock thread runs, `devices` = one thread per device, `core` = settings and threads, `requests`/`pipe` = commands, `levels`, `recorder` = record commands and disk thread, `tap` = its buffer, `take` = its files, `mp3` = MP3 via Media Foundation, `player`/`player_mf` = audio player), `record` (WAV/BWF/AIFF read/write), `testkit` (tests only).
- `tests/`: host C tests of the pure-C cable core (`ring_test.c`, `cable_sim_test.c`); `tests/vm/echoline_test.cpp` is the WASAPI tester that runs in the VM.
- `tools/`: host scripts (`*-in-vm.ps1` drive the VM over PowerShell Direct), `tools/vm/` (run **inside** the VM), `tools/installer/` (release Install/Uninstall), `tools/vmsetup/` (unattended VM).
- `docs/`: roadmap and blueprint.

## Audio format contract (M6)
Each cable has exactly **one** format, configured in its Device Parameters and used by both endpoints; the driver never converts. Default 48,000 Hz, 16-bit PCM, 2 channels (4 bytes per frame). Allowed ([CableFormat.h](driver/Source/Inc/CableFormat.h)): rates 44100, 48000, 96000, 192000; `BitsPerSample` 16 (PCM), 24 (**24-bit PCM in a 32-bit container**, `wValidBitsPerSample` 24, the WASAPI exclusive layout) or 32 (IEEE float); channels 1, 2, 4, 6 (5.1), 8 (7.1) with the standard masks. An unsupported combination falls back to the default as a whole. Each wave miniport builds per-cable copies of its pin/data-range/device-format tables (`CMiniportWaveRT::BuildCableFormatTables`) with min = max.

## Core design (do not regress)
1. **One clock per cable.** `cableFrame = (QPC_now - epoch) * rate / QPC_freq`. Render and capture positions both come from it, so they never drift. Never give streams their own clocks, and never use free-running FIFOs between them.
2. **Lock-step advance (`CableCore_OnCaptureAdvance` / `_OnRenderAdvance`).** Under the cable spinlock, any position update (timer DPC or `GetPosition`) first copies render DMA → ring up to `now`, then ring → capture DMA, delayed by `L` = safety margin. **`L` defaults to 2 frames at every rate and must not go lower** (M7, 2026-12-05). The stream position is now `floor(elapsed x rate)` at 100 ns resolution, at most one frame ahead of the cable clock; `tests/cable_sim_test.c` in 100 ns mode passes with 1 frame and fails with 0 (underruns). Before M7 the sample's ms-truncated math needed 1 ms + 1 frame (49 at 48 kHz); the simulation's ms mode still shows that.
3. **Time-indexed ring with chunk tags.** The ring is indexed by absolute frame `mod N` (N = 1 s). It is split into 1 ms chunks, each tagged with the absolute chunk number that last wrote it. A chunk whose tag doesn't match reads as **zeros**. That means silence when idle, no stale replay, and no Reset race.
4. Copies always handle **DMA buffer wrap** (two-piece copy) and use **whole frames only**. The stream position also advances in whole frames (`UpdatePosition`: `rate * ms / 1000` with the remainder carried); the sample's byte-based math left 44.1 kHz positions mid-frame.
5. **Multi-cable means one root devnode per cable** (hardware ID `ROOT\VirtualAudioCable`). Per-cable config lives in the devnode's `Device Parameters` key: `CableName`, `SampleRate`, `BitsPerSample`, `Channels`, `SafetyFrames`. Endpoint names are "<CableName> Input" and "<CableName> Output". The defaults are "CABLE Input" and "CABLE Output".
6. Glitch counters and peak levels are exposed through a custom KS property set for the manager.

## Kernel rules (never violate)
1. No user-mode C++: no STL, exceptions, RTTI or global `new`/`delete`. Use the sample's tagged pool `new (POOL_FLAG_NON_PAGED, TAG)`.
2. Everything touched in the audio path (timer DPC, `Advance`, `ReadBytes`/`WriteBytes` replacements) is **non-paged** memory from `ExAllocatePool2(POOL_FLAG_NON_PAGED, ...)`. Code on that path must not live in a `PAGED_CODE` section.
3. No sleeping or blocking at `DISPATCH_LEVEL`. Use only `KSPIN_LOCK`, never `KMUTEX`/`FAST_MUTEX` in the timer or position paths.
4. Clean teardown: every allocation is freed with `ExFreePoolWithTag`, and `Cleanup()` is safe to call twice. Nothing leaks on unload or surprise removal.
5. Keep SAL annotations (`_In_`, `_Out_`, `_IRQL_requires_max_`, …) so WDK Code Analysis stays clean.
6. Ring core logic is written so it can be compiled in user mode for unit tests: no kernel calls inside the pure index and copy math.

## Engine rules (never violate)
1. Code on the audio thread (`Mixer::process`, `LinkReader::read`, `LinkWriter::write` and all `dsp` `process` calls) never allocates, locks, logs or calls the system. Tests wrap it in `echoline_testkit::no_alloc`.
2. Every setting change fades over 5 ms. Filters crossfade between the old and the new filter; moving the coefficients clicks, and copying the old state rings (both were tried). `no_switch_clicks` in `mixer/tests/mixer.rs` must cover each new switch.
3. A control exists once, in `params.rs`. Saved files use names, so never rename one without reading the old name.
4. Two device clocks meet only through `io::link`. It steers by timestamps, not by how full the buffer is.

## Roadmap (summary; details in docs/ROADMAP.md)
- **M0** Setup: CLAUDE.md, git, pristine sample commit, file map. The user installs WDK 10.0.26100 and sets up the VM.
- **M1** One working cable: ring, `CCable`, locked format tables, stream wiring, INF rename.
- **M2** Hardening: ring unit tests, WPP, Driver Verifier, stress, latency measurement.
- **M3** Multiple cables: per-instance config and per-instance friendly names.
- **M4** `echoline` CLI: list/add/remove/rename/set/restart.
- **M5** GUI manager: level meters, glitch counters, tray icon.
- **M6** More formats.
- **M7** Low latency: packet mode, small IAudioClient3 periods, 3–6 ms target.
- **M8** Installer. No EV certificate: the release is test-signed and the installer turns on test mode (needs Secure Boot off). Plan: free attestation signing through OSSign once the repo is public.
- **M10-M19** Echoline Mixer: a Rust audio engine (`engine/`) with the features of VoiceMeeter Potato. Steps, design and parameter table: [docs/ROADMAP-MIXER.md](docs/ROADMAP-MIXER.md).

## Verification
VM test guide for M1: [docs/VM-TEST-M1.md](docs/VM-TEST-M1.md). **Test VM is automated:** `tools\new-test-vm.ps1 -IsoPath <win11.iso>` (host, admin) creates the Hyper-V VM unattended, using the answer file in `tools\vmsetup\`. It saves the login to `out\vm\`. `tools\copy-bundle-to-vm.ps1` copies the bundle in through Guest Services. Build the VM bundle with `.\tools\make-vm-bundle.ps1`, which creates `out\vm-bundle-<Config>\` (package, cert, devcon, and the VM scripts in `tools\vm\`). The `tools\vm\*.ps1` scripts are for the **VM only**.
- **Here, every step:** review the diff against the kernel rules. Grep the audio path for paged allocations, `std::` and blocking calls. Check the `.vcxproj` file lists. Run `tests/ring_test.c` and `tests/cable_sim_test.c`. Both must pass. Run a Code Analysis build for driver changes.
- **On the VM (the user):**
  1. Build `Debug|x64`.
  2. Run `bcdedit /set testsigning on` and reboot.
  3. Run `devcon install echoline.inf ROOT\VirtualAudioCable`, or `echoline add` from M4 on.
  4. Check Device Manager for a clean device and `mmsys.cpl` for the endpoints.
  5. Play a 1 kHz sine into Input and record Output in Audacity. Pass means no dropouts or clicks, and silence on stop.
  6. Run the stress tests with Driver Verifier on.

## Build setup (working on this host since M1)
**Build:** run `.\build.ps1` (Debug) or `.\build.ps1 -Configuration Release` from the repo root. The test-signed package lands in `driver\x64\<Config>\package\` (`echoline.sys`, `.inf`, `.cat`). Copy that folder to the VM.

Prerequisites, all installed on this host:
- VS 2022 BuildTools 17.14 with:
  - MSVC v143 14.44
  - **MSVC v143 Spectre-mitigated libs** (`Microsoft.VisualStudio.Component.VC.Runtimes.x86.x64.Spectre`)
  - **Windows Driver Kit** (`Component.Microsoft.Windows.DriverKit.BuildTools`), which provides the `WindowsKernelModeDriver10.0` toolset
- NuGet CLI (`winget install Microsoft.NuGet`).

Gotchas that are already handled. Don't undo these fixes:
- **NuGet WDK version is 10.0.26100.6584** in [packages.config](packages.config) and [Directory.Build.props](Directory.Build.props), together with `Microsoft.Windows.SDK.CPP(.x64)` of the same version, x64 only. Upstream's 10.0.28000.x only ships `DriverKit.Build.Tasks.18.0` (VS 2026) and fails on VS 2022 with MSB4062.
- **`Directory.Build.props` anchors package paths** to the repo root with `$(MSBuildThisFileDirectory)`.
- **[Directory.Build.targets](Directory.Build.targets) adds `bin\<ver>\x64` to `ExecutablePath`.** The x64 WDK package has no x86 tools, so without it stampinf isn't found.
- **Use the 64-bit MSBuild** (`MSBuild\Current\Bin\amd64\MSBuild.exe`). With the 32-bit one, InfVerif/ApiValidator look for x86 tools and fail.
- **NuGet source:** this host's NuGet.Config has no nuget.org source, so restore passes `-Source https://api.nuget.org/v3/index.json` (build.ps1 does this).
- **Always build with `/nr:false`** (build.ps1 does this). Leftover MSBuild worker processes block the VS installer (exit code 8006).

## File map (upstream commit `bc620750290b6bd463a8168ade5e54255ab9cac7`, 2026-12-02)
Blueprint names differ from the real tree. Use these:
| Concern | Real location |
|---|---|
| `IAdapterCommon` interface (add `GetCable()`) | [driver/Source/Inc/common.h](driver/Source/Inc/common.h) (`DECLARE_INTERFACE_(IAdapterCommon…)` ~L248) |
| `CAdapterCommon` class + `Init`/dtor | [driver/Source/Main/common.cpp](driver/Source/Main/common.cpp) (class ~L35). There is no `adaptercommon.h` |
| DriverEntry / AddDevice / StartDevice | [driver/Source/Main/adapter.cpp](driver/Source/Main/adapter.cpp) |
| Stream → adapter | `m_pMiniport->GetAdapterCommObj()` ([minwavert.h](driver/Source/Main/minwavert.h) ~L203, weak ref `m_pAdapterCommon`) |
| Stream transfer path | [driver/Source/Main/minwavertstream.cpp](driver/Source/Main/minwavertstream.cpp): `UpdatePosition` (~L1302) calls `WriteBytes` (capture, tone ~L1392) / `ReadBytes` (render, SaveData ~L1425); `TimerNotifyRT` (~L1547, `ExAllocateTimer` ~L243); `SetState` (~L1126+) |
| Tone / file-save (to remove from the path) | `Source/Utilities/ToneGenerator.*`, `Source/Utilities/savedata.*` (`m_ToneGenerator`, `m_SaveData` in the stream) |
| Render formats (Input) | [driver/Source/Filters/speakerwavtable.h](driver/Source/Filters/speakerwavtable.h): the layout template; the real per-cable tables are built at runtime (`BuildCableFormatTables`) |
| Capture formats (Output) | [driver/Source/Filters/micarraywavtable.h](driver/Source/Filters/micarraywavtable.h): same, template only |
| Cable ring (pure C, unit-tested) | [driver/Source/Inc/CableRingCore.h](driver/Source/Inc/CableRingCore.h). Tests are in [tests/ring_test.c](tests/ring_test.c) |
| Cable sync logic (pure C, simulated) | [driver/Source/Inc/CableCore.h](driver/Source/Inc/CableCore.h). Simulation in [tests/cable_sim_test.c](tests/cable_sim_test.c) |
| Kernel wrapper (spinlock, memory, QPC) | [driver/Source/Inc/cable.h](driver/Source/Inc/cable.h), [driver/Source/Main/cable.cpp](driver/Source/Main/cable.cpp) (`CCable`, owned by `CAdapterCommon::m_pCable`) |
| Topology filters | `Source/Filters/speakertopo*`, `micarraytopo*`, `micarray1toptable.h`, `minipairs.h` |
| INF (UTF-16 `.inx`, **no** `Package\*.inf` in source) | [driver/Source/Main/echoline.inx](driver/Source/Main/echoline.inx): HWID `ROOT\VirtualAudioCable`, `[Strings]` `ECHOLINE_SA.DeviceDesc` and `*.szPname` filter names, `TODO-Set-Provider`/`MfgName` |
| Pool `new` operators | `Source/Inc/NewDelete.h`, `Source/Main/NewDelete.cpp` |
| Diagnostic counters (KS property for tools) | [driver/Source/Inc/echolineprops.h](driver/Source/Inc/echolineprops.h), handler in `minwavert.cpp` |
| Per-cable config (Device Parameters) | `CAdapterCommon::ReadCableConfig` in [driver/Source/Main/common.cpp](driver/Source/Main/common.cpp), called from `Init` before the endpoints exist. Value rules in [cable.h](driver/Source/Inc/cable.h). It also sets the devnode FriendlyName to `CableName` |
| WPP tracing | [driver/Source/Inc/trace.h](driver/Source/Inc/trace.h) (provider `{57e62192-4086-4873-b2ae-9b602c0f6db6}`). WPP is enabled per file in `Main.vcxproj` (`adapter.cpp`, `cable.cpp`, `common.cpp`, `minwavertstream.cpp`); a new traced file needs the same metadata plus `#include "<file>.tmh"` after `trace.h`. Capture with `tools\trace-in-vm.ps1` |

## Status
- **M0 done.**
- **M1 code done. Debug and Release builds are clean (warnings are errors, InfVerif and ApiValidator pass). VM loopback test passes bit-exact in exclusive mode (2026-12-05, `tools\test-in-vm.ps1 -Exclusive`). Passes after a VM restart too. Stress and Driver Verifier pass (`tools\stress-in-vm.ps1 -Verifier`).**
  - Ring and clock tests pass on the host. Build them from a VS x64 prompt in `tests/` with `cl /nologo /W4 /WX /I..\driver\Source\Inc ring_test.c`.
  - Stream wiring:
    - `SetState(RUN)` registers the stream with the cable at the same QPC used for its DMA timestamp.
    - Leaving RUN, STOP and the destructor all unregister it.
    - `UpdatePosition` → `ReadBytes(qpc)` → `CCable::OnRenderAdvance` for render, and `WriteBytes(qpc, bytes)` → `CCable::OnCaptureAdvance` for capture.
- **M2 (host part) in progress:**
  - WDK Code Analysis is clean for the cable code. Run `MSBuild … /p:RunCodeAnalysis=true`. The remaining warnings are all upstream sample code: C26495 uninitialized members (pool memory is zeroed), `adapter.cpp` C6387 (intentional NULL test), `minwavert.cpp` C28182 (false positive), and `tonegenerator.cpp` (removed in M3).
  - **Simulation:** `tests/cable_sim_test.c` runs the real `CableCore.h` against a model of the sample's position, timer and notification math and of the audio engine. The model includes jitter, late DPCs, GetPosition polling and pause/resume. Build with `cl /nologo /W4 /WX /O2 /I..\driver\Source\Inc cable_sim_test.c`, then run `cable_sim_test.exe [minutes]`.
  - Result: 1.5 h simulated with 0 lost, repeated or stale frames, a constant 49-frame latency, and 0 underruns.
  - The informational scenarios show `L = 0` underrunning, and a 30 ms-starved engine glitching on any driver.
  - VM tools: `latency-in-vm.ps1` (exclusive: median 12.0 ms, 10.9–12.3 ms, 2026-12-05), `trace-in-vm.ps1` (WPP), stress row 6.3 via `echoline_test.exe --switch-default 5 --exclusive --device <id>` with a second cable as the other device (in an enhanced session Windows shows only "Remote Audio" to the user's desktop and hides the cable, so that route does not work). **6.3 passed 2026-12-05.**
  - Shared-mode tests from the remote PowerShell session can record silence (seen 2026-12-05; on 2026-12-27, with the user signed in, they carried audio like the desktop); exclusive mode is unaffected. To be safe, run shared-mode tests in the signed-in console session (**basic**, not enhanced, VMConnect session) with `tools\vm\run-interactive.ps1`. Result 2026-12-05: shared mode carries audio with ~11.5 ms latency (11.3-12.3); not bit-exact (the mixer's float processing, ±1 LSB as in M1).
  - **M2 done (2026-12-05).** The GUI was checked by the user in the VM the same day (meters, tray).
- **M3 done (2026-12-05):**
  - Any number of cables: the one-instance limit, `CSaveData` and the tone generator are gone. Each cable reads `CableName`, its format and `SafetyFrames` from its Device Parameters. `SafetyFrames` is clamped to 2..rate/2 (`EcholineFormat_Min/MaxSafetyFrames` in `CableFormat.h`, mirrored in `CableConfig.cs`).
  - Endpoint names: Windows shows `<pin name> (<devnode FriendlyName>)`. The driver sets FriendlyName = `CableName`, and the topology bridge pins carry fixed Name GUIDs ([echolinenames.h](driver/Source/Inc/echolinenames.h)) whose `MediaCategories` entries the driver writes in DriverEntry. So a cable named Second shows as "Input (Second)" / "Output (Second)" (option A, chosen by the user 2026-12-05). The render bridge pin must not use category `KSNODETYPE_SPEAKER`: Windows then always says "Speakers" and ignores the Name GUID, so it uses `KSNODETYPE_LINE_CONNECTOR`. A device restart (disable/enable) is enough to pick up a new name.
  - `tools\multicable-in-vm.ps1 -Count N`: N cables at once, staggered exclusive loopbacks (cross-talk check), then back to one cable. 3 and 5 cables pass.
  - The tester finds cables by hardware ID, not by name; with several cables pass `--device <instance id>`. `test-in-vm.ps1` and `stress-in-vm.ps1` expect exactly one cable.
- **M4 code done (2026-12-05):** `manager\Echoline.sln` (C# .NET 8): `Echoline.Core` (`CableManager`: SetupAPI/newdev/CfgMgr32 P/Invoke; `CableConfig`: the same value rules as the driver), the `echoline` CLI and `Echoline.Tests` (xunit, 26 tests).
  - Commands: `list`, `add <name> [--safety N]`, `remove`, `rename`, `set`, `restart`, `install-driver <inf>`. Names are unique (case-insensitive); a cable is picked by name or device ID. Exit 3 = done but reboot needed.
  - `add` creates the devnode, writes Device Parameters, then `DiInstallDevice` (driver from the driver store), so the driver starts with the right name. Changes restart the device with `DIF_PROPERTYCHANGE`.
  - Build: `.\tools\build-manager.ps1` (tests, then a self-contained `out\tools\echoline.exe`). VM check: `.\tools\manager-in-vm.ps1` (every command, endpoint names, loopback after add/restart): passes.
  - `manager\nuget.config` adds nuget.org, which this host's global NuGet.Config lacks.
- **M6 code done (2026-12-05):** per-cable formats (see the format contract). `CableFormat.h` holds the rules (shared by driver, `ring_test.c`, the tester and, mirrored, `Echoline.Core.CableConfig`). The ring's chunk count grows with the rate (1024/2048/4096 chunks of 64 frames, ~1.37 s; up to 8 MB per cable at 192 kHz 7.1).
  - **Windows caches each endpoint's device format** and keeps it when the cable's format changes, so shared-mode apps fail until it is updated. `echoline add`/`set` set it through `IPolicyConfig::SetDeviceFormat` (`Echoline.Core\EndpointFormat.cs`); the tester has `--sync-format`.
  - Tests: `cable_sim_test.exe [minutes] [rate] [frameBytes]` passes at 44.1/48/96/192 kHz; `ring_test` covers every frame size and ring size; `tools\formats-in-vm.ps1` (13 formats bit-exact in exclusive mode, Windows device format checked) and `multicable-in-vm.ps1 -Formats ...` (mixed formats at once) pass.
- **M5 done (2026-12-05; GUI checked by the user in the VM):** `KSPROPERTY_ECHOLINE_LEVELS` returns the peak per channel since the last read (`CableCore_Meter` in the render copy path; reading resets it). `Echoline.Core.CableMonitor` reads levels and counters (no admin needed); `echoline status <name>` prints them live. `manager\Echoline.Gui` (WPF, `EcholineManager.exe`, asInvoker since M9: changes go through the Echoline service): cable cards with live meters (`MeterBallistics`: -60..0 dBFS, 24 dB/s fall), glitch counters, add/settings/restart/remove, tray icon (closing hides to the tray; `--tray` starts hidden; `--preview` shows made-up cables to check the layout without a driver).
- **M7 code done (2026-12-05):** `UpdatePosition` uses 100 ns math; a packet completes when the position passes its end (`TimerNotifyRT`), so packets need not be whole ms; the timer runs at a quarter packet (0.5-1 ms); the wave interfaces publish `DEVPKEY_KsAudio_PacketSize_Constraints2` (min period 3 ms; 2 ms passed the simulation at 48/96/192 kHz but not at 44.1 kHz under heavy jitter) for IAudioClient3. Results in the VM: engine periods min 2 ms with the first constraint (now 3 ms) vs default 10 ms; exclusive event-driven loopback latency 3.0 ms at a 3 ms period, 2.1 ms at 2 ms (bit-exact), was ~11.5 ms. Simulation: packets down to 96 frames stay exact with a 0.5 ms timer when late DPC + engine delay stay below ~half a period; slower than that glitches on any driver.
  - Tools: `echoline_test --period-ms X` (event-driven exclusive), `--engine-periods`; `latency-in-vm.ps1 -PeriodMs X` (until 2026-12-27 the script ignored `-PeriodMs` and tested the default period; at 3 ms the result depends on the VM's timing, see the next line); `cable_sim_test.exe minutes rate frameBytes 1 packetFrames dpcUs [safety]`.
- **32-bit float done (2026-12-05):** Windows' endpoint builder only asks a pin for formats when the pin lists a PCM data range; with a float range alone it never asks and creates no endpoints. So a float cable's pin lists its float range plus a PCM range with the same rate, size and channels (`BuildCableFormatTables`); `DataRangeIntersection` answers a PCM request with the float format, and the device formats and `IsFormatSupported` stay float-only, so nothing is converted. `PROPOSEDATAFORMAT` also accepts a plain `KSDATAFORMAT_WAVEFORMATEX` now. Float cables loop back bit-exact (exclusive; 3.0 ms at a 3 ms period).
- **M7 shared mode (2026-12-05):** `echoline_test --period-ms X` without `--exclusive` opens an IAudioClient3 shared stream at that engine period. VM: 10 ms default 11.4 ms, 5 ms 6.4 ms (clean), 3 ms 4.4 ms (occasional glitches, VM scheduling). Shared mode is never bit-exact (mixer): since 2026-12-27 `echoline_test` passes a shared run when samples are off by 1 step at most, the first 10 ms are faded in, and nothing is lost or repeated.
- **The test VM pauses (2026-12-27):** a real-time thread in it was held up 6.5-9 ms while idle and up to 20 ms during the engine test. So dropouts at small periods in the VM are not proof of a fault in Echoline; measure the pauses in the same run. Open work: "Next, in this order" in [docs/ROADMAP-MIXER.md](docs/ROADMAP-MIXER.md).
- **Without administrator rights** `build-manager.ps1` fails in the pipe tests ("Access to the path is denied"); run it elevated.
- **M8 in progress (2026-12-05): product name Echoline** (user's choice). Driver `echoline.sys`/`echoline.inf`/`echoline.cat`, kernel service `Echoline` (M9's Windows service is `EcholineSvc`; never create, stop or delete a service named `Echoline`), device "Echoline Virtual Cable", version 1.2.1 (`<TimeStamp>1.2.1.0` in `Main.vcxproj`, `echoline.rc`). Everything VCable was renamed to Echoline: CLI `echoline.exe` (`manager\echoline-cli`), GUI `EcholineManager.exe`, `manager\Echoline.sln`, tester `echoline_test.exe`. Kept: the test VM name `VCable-Test`, its `C:\vcable` folder and `tools\vmsetup`.
  - Installer (no certificate yet, test-signed): `.\tools\make-release.ps1` builds `out\Echoline-1.0.0\` (+ zip) from `tools\installer\` (not `tools\release\`: `.gitignore` ignores `Release/`). `Install.cmd`: checks test mode from `SystemStartOptions` (the running boot, not the BCD); if off, checks Secure Boot (offers a restart into the firmware), explains test mode, asks, pauses BitLocker for one restart, sets testsigning, and registers the logon task "Echoline - finish install" that resumes after the restart. Then cert, files to Program Files\Echoline, `echoline install-driver` (DIIRFLAG_FORCE_INF; ERROR_NO_MORE_ITEMS = fine), one cable, Start menu, PATH, Settings > Apps entry. Rerunning it repairs. `Uninstall.ps1` (`echoline uninstall-driver` removes every cable and every driver package with our hardware ID) asks whether to turn test mode off.
  - **Updater (2026-12-06):** `Echoline.Core.Updates` + `Authenticode`, GUI `Updater.cs`. Daily (setting `CheckForUpdates`) anonymous call to `api.github.com/repos/1elevenop/Echoline/releases/latest`; tray balloon once per version; tray item and Settings card. On OK it downloads `Echoline-<ver>.zip` to `Program Files\Echoline\update\` (admin-only), checks SHA-256 (asset `digest`, else `<zip>.sha256`), and requires `Install.ps1`, `Uninstall.ps1`, both exes, `echoline.cat` and `echoline.sys` to be signed by the certificate that signed the running `EcholineManager.exe` (and `echoline-test.cer` to be it), then runs `Install.ps1 -StartApp` and quits. An unsigned app (dev build, or 1.0.0) cannot self-update: it opens the release page. `make-release.ps1` signs those files with `CN=Echoline Test` from `CurrentUser\My` and writes `<zip>.sha256`. **Build releases on this host only** (CI makes a new certificate each run, which would break the pin). Publish with `gh release create v<ver> <zip> <zip>.sha256`; the tag and `Echoline-<ver>.zip` must match. Bump the version in `make-release.ps1`, the three manager `.csproj`, `Main.vcxproj` `<TimeStamp>` and `echoline.rc`. If the driver is ever Microsoft-signed (OSSign), `Updates.SignedFiles` must drop the `.cat`/`.sys` pin. Opt-in tests: `ECHOLINE_RELEASE_ZIP=<zip>`, `ECHOLINE_NETWORK_TESTS=1`.
- **M9 done (2026-12-13): run without admin after install.** The LocalSystem service `EcholineSvc` (`echoline service`; never name anything `Echoline`, that is the driver's kernel service) listens on `\\.\pipe\Echoline` (one JSON line per request; SYSTEM/Admins full, INTERACTIVE read/write, network denied; no driver verbs, no file paths). Code: `manager\Echoline.Core\Service\` (`ServiceProtocol`, `ServiceDispatcher`, `PipeServer`/`ServiceClient`, `CableChanges`, `ServiceUpdater`) and `manager\echoline-cli\EcholineService.cs`, `ServiceCommands.cs`. A non-elevated `echoline` (add/remove/rename/set/restart) and the GUI (now `asInvoker`) go through it; elevated callers act directly; `--via-service` forces the pipe. Updates: the app sends only a version; the service checks it is GitHub's latest and newer, downloads to `Program Files\Echoline\update\`, verifies hash and certificate pin, and runs `Install.ps1 -Unattended` (result in `update\done.txt`, log `install.log`). `Install.ps1` registers/repairs the service; `Uninstall.ps1` removes it first. Details and lessons: docs/ROADMAP.md M9. VM checks: `service-in-vm.ps1`, `installer-in-vm.ps1`, `standarduser-in-vm.ps1`. In VM scripts, restart Windows from inside the guest: `Restart-VM -Force` is a hard reset and loses recent writes.
- **1.2.1 (2026-12-13):** removed the sample's unused registry settings (`GetRegistrySettings`, `g_DoNotCreateDataFiles`, `g_DisableToneGenerator`) and fixed the stale "1 ms + 1 frame" comments (`cable.h`, `common.cpp`); `CableFormat.h` is the truth (2 frames).
- **M10-M11 in progress (2026-12-27):** what is built and what waits for the PC is in the status table of [docs/ROADMAP-MIXER.md](docs/ROADMAP-MIXER.md). User's decisions: Rust for the new engine only (the driver stays C; the app, CLI and service stay C#); music and recording first; no screen sharing, DMX, GPIO, VBAN chat or VBAN-2-Server. The engine is a user process, not part of `EcholineSvc`. No driver change before M19. Clean-room: use only VB-Audio's public manual and the public VBAN specification. The release package contains `echoline-engine.exe` (signed; `make-release.ps1` therefore needs Rust), and `Updates.SignedFiles` pins it. The app (`MainWindow`) polls only while it can be seen and reads the cable list on `WM_DEVICECHANGE`, with a 10 s backup.
- **Known leftovers:** the solution is still `driver\SimpleAudioSample.sln` and internal C++ names keep the sample's `SimpleAudioSample` prefix.

Endpoint naming (checked in the VM, 2026-12-05): the INF `szPname` strings are not what `mmsys.cpl` shows. The part in parentheses is the devnode FriendlyName (now set per cable by the driver); the part before it comes from the topology bridge pin: its Name GUID with a `MediaCategories` entry, except that category `KSNODETYPE_SPEAKER` always shows "Speakers".
