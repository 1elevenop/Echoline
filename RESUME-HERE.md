# RESUME HERE: Virtual Audio Cable project (paused 2026-12-04)

Read this first when you come back. It covers where things stand, what's where, the phases, and the exact steps to continue.

---

## 1. Where we stopped

| Item | State |
|---|---|
| Design / blueprint | **Done.** [docs/ROADMAP.md](docs/ROADMAP.md) has the full design and milestones M0–M8. |
| App look | **Done.** [vcable-manager-mockup.html](vcable-manager-mockup.html): double-click to open. It's an interactive mockup with simulated data. |
| Driver code (M1) | **Restored from git and rebuilt 2026-12-04 (Step C done).** It builds clean and the tests pass. It has **not yet been installed in the VM.** Next is Step D. |
| Test VM | **Created 2026-12-04.** The VM is `VCable-Test` (Hyper-V), with Test Mode confirmed in the VM. The login is in `out\vm\VCable-Test-login.txt`. Steps A and B are done. |
| Windows 11 ISO | **Ready.** `Windows11_Client_x64_en-us_26300_9457.iso` is in this folder (8.43 GB, git-ignored). It was checked: Microsoft-signed `setup.exe`, contains **Windows 11 Pro**, build 26300.9457. Step A is done. |
| Hyper-V on this PC | **Off.** The VM script turns it on (one reboot). |

**What has been proven so far** (host-only, no real Windows driver test yet):
- The driver compiles with no warnings, InfVerif/ApiValidator pass, and WDK Code Analysis is clean for our code.
- **Ring buffer** unit tests pass.
- A **1.5-hour simulation** of the cable logic gave 0 lost, repeated or stale frames, with a constant latency of 49 frames (~1 ms).
- **Key finding:** a 0 ms margin between Input and Output causes dropouts. The minimum safe margin is **1 ms + 1 frame (49 frames)**, and that's the default.

---

## 2. What is in this folder now

```
RESUME-HERE.md                 <- this file
docs/ROADMAP.md                <- the blueprint (design + milestones)
vcable-manager-mockup.html     <- how the manager app will look
tools/new-test-vm.ps1          <- creates the Hyper-V test VM (host, run as Administrator)
tools/vmsetup/                 <- answer file + first-boot script used by new-test-vm.ps1
.git/                          <- full history of everything (do NOT delete if you want the code back)
```

Moved to the **Recycle Bin** on 2026-12-04: `driver/`, `tests/`, `tools/vm/`, `build.ps1`, `CLAUDE.md`, `Directory.Build.*`, `packages.config`, `packages/` (1.5 GB WDK, possibly deleted permanently because of its size), `out/`, `docs/blueprint-v0.md`, and `docs/VM-TEST-M1.md`.
**You don't need the Recycle Bin to get them back:** git has all of them.

---

## 3. Getting the driver project back (one command)

Open PowerShell in `C:\src\Echoline` and run:
```powershell
git checkout a0bbe13 -- driver tests tools/vm tools/make-vm-bundle.ps1 tools/copy-bundle-to-vm.ps1 build.ps1 CLAUDE.md Directory.Build.props Directory.Build.targets packages.config .gitignore docs/VM-TEST-M1.md docs/blueprint-v0.md
```
This restores everything **except** `tools/new-test-vm.ps1`. That way you keep the newer version, which checks that the ISO contains Windows 11 Pro.

Then rebuild. The first build downloads the WDK, about 1.5 GB:
```powershell
.\build.ps1
```

Commit history, newest first:

| Commit | What |
|---|---|
| `a0bbe13` | last full project state (use this to restore) |
| `b40b013` | automated Hyper-V test VM + bundle copy |
| `0a1dacd` | detailed VM guide Part 0 |
| `8e079e7` | M2: pure-C cable core, 1 ms safety margin, long-run simulation |
| `d31dc32` | VM test guide + VM install scripts |
| `e88a5b8` | local driver build (NuGet WDK 10.0.26100.6584, VS 2022) |
| `5843847` | M1: one cable, lock-step clock, time-indexed ring |
| `3950c87` | M0: Microsoft sample imported, roadmap |

---

## 4. Phases (milestones) and status

| Phase | Goal | Status |
|---|---|---|
| **M0** Setup | Microsoft sample imported, project rules, roadmap | Done |
| **M1** One working cable | "CABLE Input" → "CABLE Output", 48 kHz / 16-bit / stereo, silence when idle | **Code done. Next: test on a VM.** |
| **M2** Hardening | Unit tests, simulation, Code Analysis, WPP logging, Driver Verifier, stress, latency measurement | Host part done. Still to do: WPP logging + VM stress/Verifier runs |
| **M3** Multiple cables | One Windows device per cable; per-cable name/format; remove the sample's "one adapter only" limit | Not started |
| **M4** `vcable` command line | list / add / remove / rename / set / restart cables | Not started |
| **M5** Manager app (GUI) | The app in `vcable-manager-mockup.html`: meters, dropout counters, tray icon | Mockup done |
| **M6** More formats | 44.1/96/192 kHz, 24-bit, 32-bit float, up to 8 channels | Not started |
| **M7** Lower latency | Small audio periods, target total latency 3–6 ms | Not started |
| **M8** Ship it | Installer + Microsoft signing (needs an EV certificate + Partner Center account, ~US $300–600/yr) | Not started |

---

## 5. Step-by-step to continue

### Step A: Finish the Windows 11 ISO download
- Let the download complete. The final file ends in `.iso`, about 8.4 GB.
- **Only use an ISO from Microsoft.** The regular release is at microsoft.com/software-download/windows11 ("Download Windows 11 Disk Image (ISO) for x64 devices", English (United States)). Insider ISOs come from microsoft.com/software-download/windowsinsiderpreviewiso.
- Do **not** run `Windows11InstallationAssistant.exe`. It upgrades this PC instead of making a VM.
- Free space needed: about 80 GB in total (ISO plus a 64 GB VM disk).

### Step B: Create the test VM (about 1 hour, mostly waiting)
1. Open **PowerShell as Administrator**:
   ```powershell
   cd "C:\src\Echoline"
   .\tools\new-test-vm.ps1 -IsoPath ".\Windows11_Client_x64_en-us_26300_9457.iso"
   ```
2. **First run:** it turns Hyper-V on and asks you to **reboot**. Reboot, then run the same command again.
3. **Second run:** it does everything alone. It creates the VM, installs Windows 11 Pro with the local user `tester`, turns on Test Mode, installs Audacity and DebugView, and saves the checkpoint `clean-testmode`. Don't type in the VM while it runs.
4. **If it stops with "Edition 'Windows 11 Pro' is not on this ISO"**, re-run with one of the names it lists, for example `-Edition "Windows 11 Pro N"`.
5. The VM password is saved in `out\vm\VCable-Test-login.txt`.

### Step C: Bring the driver back and build it
Run the git command in section 3, then `.\build.ps1`.

### Step D: Test the cable in the VM (milestone M1)
1. **Install the driver into the VM from your PC.** Use an Administrator PowerShell **on your PC**, not inside the VM:
   ```powershell
   cd "C:\src\Echoline"
   .\tools\install-in-vm.ps1
   ```
   - **What it does:** starts the VM if needed, copies the bundle to `C:\vcable`, trusts the test certificate, creates the cable device, and prints the device status and the VM's audio endpoints.
   - **Options:** add `-Build` to rebuild the driver first, or `-Reinstall` to replace an existing cable device.
   - **Two windows, don't mix them up:**
     - Commands with `C:\src\…` run on **your PC**.
     - Commands with `C:\vcable` run **inside the VM**, in the window titled "VCable-Test on MYPC – Virtual Machine Connection".
2. **Run the automatic loopback test from your PC** (Administrator PowerShell):
   ```powershell
   .	ools	est-in-vm.ps1            # 30 s;  -Seconds 600 for a 10-minute soak
   ```
   - It plays a numbered test signal into the cable and records the other end.
   - It reports PASS/FAIL, bit-exactness, dropped/repeated frames, silence before and after, and latency.
   - The tester source is `tests\vm\vcable_test.cpp`; it builds with `tools\build-tester.ps1`.
3. **Connect to the VM:** Hyper-V Manager → right-click **VCable-Test** → **Connect** → Connect, and log in with the saved password. Sound plays on your PC by default.
4. Follow `docs/VM-TEST-M1.md` (restored in Step C), Parts 2–7:
   - check the device and endpoint names;
   - record a 1 kHz tone through the cable in Audacity;
   - check for silence when idle;
   - run the stress tests and Driver Verifier.
5. Fill in the report template at the bottom of that guide and give it to Claude.

### Step E: Then, in order
- Fix whatever the VM test finds.
- Then **M2**: WPP logging and the Verifier runs.
- Then **M3**: multiple cables.
- Then **M4**: the CLI.
- Then **M5**: the real manager app.
- Then **M6–M8**.

---

## 6. Things already installed on this PC (for the build)

- **VS 2022 Build Tools 17.14** with MSVC v143, **Spectre-mitigated libs**, and the **Windows Driver Kit** component.
- **NuGet CLI** (installed with winget).
- **Build gotchas, already handled in the restored files:**
  - WDK NuGet **10.0.26100.6584**. The 28000 version needs VS 2026.
  - Use the **64-bit MSBuild**.
  - Restore packages from nuget.org explicitly.
  - Build with `/nr:false`. Leftover MSBuild processes block the VS installer (error 8006).

---

## 7. How to restart with Claude

Start a new session in `C:\src\Echoline` and say:
> "Read RESUME-HERE.md and continue from Step ___."

Rules carried over for this project:
- Don't use agy/Antigravity.
- Install and test drivers **only in the VM**, never on this PC.

---

## 8. LATEST STATUS (2026-12-04, 13:50) - start here next time

- **The driver works in the VM:** device OK, ProblemCode 0, endpoints "Speakers (Virtual Audio Cable (WDM))" and "Microphone Array (Virtual Audio Cable (WDM))".
- **Loopback test** (`.\tools\test-in-vm.ps1`, Administrator PowerShell on the PC). The last full report, from the older tester:
  - **Good:** idle silent; 851,007 frames bit-exact; 0 dropped, 0 repeated, 0 gaps; latency 11.6 ms.
  - **Bad:** 589,056 frames (~41%) not bit-exact. The first 480 frames (10 ms) were missing, and there were 152 non-zero frames after stop.
- **Tester fixes already made** (in `tests/vm/vcable_test.cpp`):
  - It uses the float mix format: the 16-bit autoconvert path resampled the signal.
  - The signal is at -12 dBFS: full scale triggered the Windows engine limiter.
  - Analysis is fast and indexed, and it prints the first 5 mismatching frames.
- **Next steps:**
  1. Run `.\tools\test-in-vm.ps1` and read the "mismatch at signal frame ..." lines in `out\vm\last-loopback-report.txt`.
  2. Fix the cause. Likely places to look: `CableCore_OnCaptureAdvance` / the render push alignment, or the ring chunk zeroing on a partial write.
  3. Reinstall with `.\tools\install-in-vm.ps1 -Build -Reinstall`, then repeat until the test passes.
  4. Do the M1 stress tests (`docs/VM-TEST-M1.md` Part 6–7).
- **Tell Claude:** "Read RESUME-HERE.md section 8 and continue."
