# M1 VM Test Guide: one Virtual Audio Cable

Goal: prove that audio played into **CABLE Input** comes out of **CABLE Output**:
- unchanged,
- with no dropouts or clicks,
- with silence when nothing plays,
- and with no crashes across start/stop, disable/enable, sleep and removal.

Run every step **inside the test VM**. Never install this driver on your main PC.
Each part ends with a **Report** line. Copy those results into the report template at the bottom and send it back.

---

## Part 0: One-time VM setup

1. **Create a Windows 11 x64 VM.** Hyper-V, VMware or VirtualBox all work. Give it 4 GB of RAM and 2 or more vCPUs, and enable its virtual sound card so you can hear audio.
2. **Turn Secure Boot off.** Test-signed drivers can't load with Secure Boot on.
   - Hyper-V: VM **Settings → Security**, untick **Enable Secure Boot**. The VM must be off.
   - VMware: **VM Settings → Options → Advanced**, untick Secure Boot.
3. Boot the VM. In an **elevated** Command Prompt, run:
   ```
   bcdedit /set testsigning on
   shutdown /r /t 0
   ```
   After the reboot, the desktop corner shows "Test Mode". That's expected.
4. Install **Audacity** in the VM (audacityteam.org).
5. Optional but recommended for later parts: install **DebugView** from Microsoft Sysinternals, to see driver log messages.
6. **Take a VM checkpoint/snapshot now** and name it `clean-testmode`. If anything goes wrong, revert to it.

---

## Part 1: Build the bundle on the host

On the host, in PowerShell at the repo root:
```powershell
.\tools\make-vm-bundle.ps1
```
This builds Debug and creates `out\vm-bundle-Debug\` with:

| File | Purpose |
|---|---|
| `package\` | `SimpleAudioSample.sys`, `.inf`, `.cat` (test-signed driver) |
| `VirtualCableTest.cer` | test certificate that signed the package |
| `devcon.exe` | creates the root device (from the WDK) |
| `install.ps1`, `status.ps1`, `uninstall.ps1` | VM helper scripts |
| `BUILD-INFO.txt` | the commit that was built. Include it in your report |

Copy the whole `vm-bundle-Debug` folder into the VM, for example to `C:\vcable\`.

---

## Part 2: Install

In the VM, open **PowerShell as Administrator**:
```powershell
cd C:\vcable
Set-ExecutionPolicy -Scope Process Bypass
.\install.ps1
```
The script checks test signing, trusts the certificate, runs `devcon install … ROOT\VirtualAudioCable`, then prints the status.

**Pass:**
- The device status is `OK` and `ProblemCode` is `0`.
- Device Manager → **Sound, video and game controllers** shows **Virtual Audio Cable (WDM)** with no yellow icon.

If it fails:

| Symptom | Meaning / fix |
|---|---|
| Code **52** | The signature isn't trusted. Test signing is off or Secure Boot is on (see Part 0). |
| Code **10** | The driver failed to start. Send the DebugView log (Part 7) and the Event Viewer → System errors. |
| devcon says "already exists" | Run `.\uninstall.ps1` first. |

**Report:** install result, ProblemCode, Device Manager name.

---

## Part 3: Endpoints and format

1. Press Win+R and run `mmsys.cpl`.
2. **Playback** tab: find the cable's playback device. Note its **exact name**.
3. **Recording** tab: find the cable's recording device. Note its **exact name**.
4. For each of the two, open **Properties → Advanced**. The default format must be **2 channel, 16 bit, 48000 Hz (DVD Quality)**, and it must be the only choice.
5. In the same dialogs, on the **Enhancements / Advanced** tabs, turn off any audio enhancements. Leave "Allow applications to take exclusive control" on.

**Pass:** both endpoints exist, and both show only 2ch / 16-bit / 48000 Hz.

> Known open item: Windows may show generic names (such as "Speakers" / "Microphone Array") instead of "CABLE Input" / "CABLE Output". That isn't a failure for M1. Write down exactly what you see.

**Report:** exact playback name, exact recording name, format shown for each.

---

## Part 4: Loopback test (the main test)

### 4a. Hear it
1. In `mmsys.cpl` → **Recording** → cable recording device → **Properties → Listen**: tick **Listen to this device**, choose the VM's real speakers, then OK.
2. Set the cable's **playback** device as the **Default Device**.
3. Play any music or a YouTube video in the VM.

**Pass:** you hear the audio through the VM speakers, with no stutter, crackle or speed change. Leave it playing for 2 minutes.

Afterwards, turn **Listen** back off and set your normal speakers as the default again.

### 4b. Record a 1 kHz tone with Audacity
1. In Audacity, open **Edit → Preferences → Audio Settings**:
   - Host: **Windows WASAPI**
   - Playback device: the cable's **playback** endpoint (CABLE Input)
   - Recording device: the cable's **recording** endpoint (CABLE Output)
   - Channels: **2 (Stereo)**
   - Project rate: **48000 Hz**
2. In **Preferences → Recording**, tick **Hear other tracks while recording (overdub)**.
3. Run **Generate → Tone**: Sine, 1000 Hz, amplitude 0.5, duration **60 s**.
4. Click into empty space below the track so nothing is selected, then press **R** (Record). Audacity plays the tone into CABLE Input and records CABLE Output into a new track at the same time. Press **Space** after the tone ends.
5. Look at the recorded track: zoom in (Ctrl+1) at a few spots along it.

**Pass:**
- The recorded track is a continuous sine for the full 60 s.
- There are no flat gaps, spikes or clicks. Use **Analyze → Find Clipping** and look for odd spots, and zoom in around the start, middle and end.
- After the tone ends, the recording is a **perfectly flat line at 0**: digital silence, not low noise.

### 4c. Silence when idle
1. With nothing playing, record CABLE Output for 10 s.
2. Select the recording and run **Analyze → Plot Spectrum**, or **Effect → Amplify** to see the "New peak amplitude".

**Pass:** peak is `-inf dB`. Every sample is exactly zero.

### 4d. Null test (optional, proves bit-exactness)
1. Copy the generated tone and the recorded tone into two tracks. Align the recorded one so the waveforms line up: zoom to sample level and use the Time Shift tool.
2. Select the recorded track and run **Effect → Invert**.
3. Select both tracks and run **Tracks → Mix → Mix and Render to New Track**.

**Pass:** the mixed track is silence, or below about -90 dB. Small residue is fine if Windows applied volume. Keep both endpoint volumes at **100%**.

**Report:** 4a OK/not, 4b result (any gaps or clicks, with times), 4c peak value, 4d residue level if done.

---

## Part 5: Latency estimate

1. Generate **Generate → Rhythm Track** (or a short click every 1 s) for 10 s.
2. Record it through the cable as in 4b.
3. Zoom in on the first click in both tracks, select from the original click to the recorded click, and read the selection length at the bottom (set the format to milliseconds).

Note: Audacity applies its own latency correction (**Preferences → Recording → Latency compensation**). Set that to **0 ms** for this measurement.

**Expected:** roughly 10–30 ms. That's the Windows audio engine's own buffering. The driver itself adds about 0 ms.

**Report:** measured offset in ms.

---

## Part 6: Stress and stability

Do these in order. Keep Audacity or a media player streaming into CABLE Input while the recorder or "Listen" reads CABLE Output, unless a step says otherwise.

| # | Test | Pass |
|---|---|---|
| 6.1 | Start and stop playback **10×** quickly (play/pause in the media player). | No crash. Audio resumes each time, with no burst of old audio on resume. |
| 6.2 | Start and stop **recording** 10× while playback continues. | No crash. Each new recording starts clean. |
| 6.3 | Change the default playback device away from the cable and back, 5×, while playing. | No crash. |
| 6.4 | Device Manager → Virtual Audio Cable → **Disable**, then **Enable**, while streaming. | No crash. Endpoints come back and audio works again. |
| 6.5 | **Sleep** the VM (Start → Power → Sleep), wake it, then play again. Use Hibernate if Sleep isn't available. | No crash. Audio works after wake. |
| 6.6 | Run `.\uninstall.ps1` **while audio is playing**. | No crash. Device and endpoints disappear. |
| 6.7 | Run `.\install.ps1` again, then repeat 4a. | Works again after reinstall. |

**Report:** pass/fail per row, plus what happened on any failure.

---

## Part 7: Driver Verifier pass (catches hidden memory and IRQL bugs)

1. Elevated prompt:
   ```
   verifier /standard /driver SimpleAudioSample.sys
   shutdown /r /t 0
   ```
2. After the reboot, repeat **Part 4a, 4b and Part 6 rows 6.1, 6.2, 6.4, 6.6**.
3. Turn Verifier off when done:
   ```
   verifier /reset
   shutdown /r /t 0
   ```

**Pass:** no blue screen.

### If the VM crashes (blue screen)
1. Note the **stop code** shown on the blue screen.
2. After the reboot, collect `C:\Windows\MEMORY.DMP` or the newest file in `C:\Windows\Minidump\`.
3. Send the file and the stop code. If you have WinDbg, `!analyze -v` output is enough.
4. Revert to the `clean-testmode` snapshot before continuing.

### Driver log (DebugView)
The Debug build prints messages, for example `Cable registration failed` or `Stream format does not match the cable`.
1. Run DebugView as Administrator.
2. Tick **Capture → Capture Kernel** and **Enable Verbose Kernel Output**.
3. Reproduce the problem, then **File → Save**, and attach the log.

---

## Part 8: Clean up
```powershell
.\uninstall.ps1
```
Then revert to the `clean-testmode` snapshot to start the next round fresh.

---

## Report template (copy, fill in, send back)

```
BUILD-INFO: <paste BUILD-INFO.txt>
VM: <Hyper-V/VMware/VirtualBox>, Windows build <winver>

Part 2 install:        PASS / FAIL  (ProblemCode = __ )
Part 3 names:          playback = "____________"   recording = "____________"
Part 3 format:         playback = ______   recording = ______
Part 4a listen:        PASS / FAIL  notes:
Part 4b sine 60 s:     PASS / FAIL  gaps/clicks at: 
Part 4c idle peak:     ______ dB
Part 4d null residue:  ______ dB (optional)
Part 5 latency:        ______ ms
Part 6:  6.1 __  6.2 __  6.3 __  6.4 __  6.5 __  6.6 __  6.7 __
Part 7 verifier:       PASS / FAIL  (stop code: ______)
Attachments:           DebugView log? dump? screenshots of mmsys.cpl?
```
