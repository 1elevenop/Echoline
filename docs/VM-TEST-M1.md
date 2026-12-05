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

### Fast path (recommended): automated with two scripts
Do the manual steps below only if this fails, or if you use VMware or VirtualBox.

1. **Download a Windows 11 ISO** (see 0.2). Choose **English (United States)**, or pass the matching `-Locale` (for example `en-GB` for English International).
2. Open **PowerShell as Administrator** at the repo root and run:
   ```powershell
   .\tools\new-test-vm.ps1 -IsoPath "$env:USERPROFILE\Downloads\<your>.iso"
   ```
   - **If Hyper-V isn't on yet:** the script turns it on and asks you to **reboot**. Reboot, then run the same command again.
   - **Then it works on its own:**
     - creates the VM (Gen 2, TPM, Secure Boot off, 4 GB, 2 CPUs, 64 GB);
     - installs Windows 11 Pro with a local `tester` account;
     - turns on test signing and installs Audacity and DebugView;
     - powers the VM off and takes the `clean-testmode` checkpoint.
   - **Time and login:** it takes 30–60 minutes and you don't need to touch the VM. The login is saved to `out\vm\VCable-Test-login.txt`.
3. **Copy the test bundle into the VM.** Run this; it builds the driver and copies the files to `C:\vcable`:
   ```powershell
   .\tools\copy-bundle-to-vm.ps1
   ```
4. **Connect.** In Hyper-V Manager, right-click **VCable-Test → Connect**. In the dialog, open Show Options → Local Resources → Remote audio → **Play on this computer**, then Connect. Log in with the saved password. The desktop corner shows **"Test Mode"**.
5. Continue with **Part 2**. You can skip Part 1, because step 3 already did it.

### Manual path
These steps use **Hyper-V**, which is built into Windows 11 Pro. VMware and VirtualBox notes are at the end of this part. Plan on about an hour, most of it spent waiting for Windows to install.

### 0.1 Turn on Hyper-V (host, once)
1. Press **Win**, type `Turn Windows features on or off`, and open it.
2. Tick **Hyper-V**, with both of its sub-items (Hyper-V Management Tools and Hyper-V Platform), then click OK.
3. Reboot when asked.

You can also do this from an elevated PowerShell:
```powershell
Enable-WindowsOptionalFeature -Online -FeatureName Microsoft-Hyper-V -All
```
If the option is greyed out, virtualization is disabled in your BIOS/UEFI. Turn on Intel VT-x or AMD SVM there.

### 0.2 Download a Windows 11 ISO (host)
1. Go to **microsoft.com/software-download/windows11**.
2. Under **Download Windows 11 Disk Image (ISO) for x64 devices**, pick **Windows 11 (multi-edition ISO)**, then your language.
3. Download the 64-bit ISO, which is about 6–7 GB.

### 0.3 Create the VM (host, Hyper-V Manager)
1. Press **Win**, type `Hyper-V Manager`, and open it. Select your PC in the left pane.
2. Go to **Action → New → Virtual Machine…** and click Next.
3. **Name:** `VCable-Test`.
4. **Generation:** choose **Generation 2**. This is required for Windows 11.
5. **Memory:** `4096` MB. Untick **Use Dynamic Memory**.
6. **Networking:** choose **Default Switch**, which gives the VM internet access.
7. **Hard disk:** create a new disk of `64` GB.
8. **Installation options:** choose **Install an operating system from a bootable image file** and browse to the ISO.
9. Click **Finish**. Don't start the VM yet.

### 0.4 VM settings before the first boot
Right-click the VM and choose **Settings…**:
1. **Security:**
   - Tick **Enable Trusted Platform Module**. Windows 11 setup requires a TPM.
   - Leave **Enable Secure Boot** ticked for now. Windows 11 setup checks for it; you'll turn it off in step 0.6.
2. **Processor:** set the number of virtual processors to `2` or more.
3. **Checkpoints:** untick **Use automatic checkpoints**. That way you only get the checkpoints you take yourself.
4. Click OK.

### 0.5 Install Windows in the VM
1. Double-click the VM to open its window, then click **Start**.
2. When it shows **"Press any key to boot from CD or DVD…"**, click inside the window and press a key straight away.
   - If you miss it and see a boot error: Action → Reset, then try again.
3. Go through setup:
   - **I don't have a product key** is fine for a test VM, because it can run unactivated.
   - Choose **Windows 11 Pro**, then **Custom: Install Windows only**, and pick the empty 64 GB disk.
4. After setup reboots, the first-run screens ask you to sign in.
   - Either sign in with a Microsoft account, or make a local account. For a local account, press **Shift+F10** at the network or sign-in screen, run `start ms-cxh:localonly`, and follow the prompt.
   - Give the account a password. Enhanced session (step 0.7) needs one.
5. Finish setup until you reach the desktop. Optionally run Windows Update once, then reboot.

### 0.6 Turn Secure Boot off (test-signed drivers can't load with it on)
1. Inside the VM: Start → Power → **Shut down**. Wait until Hyper-V Manager shows the VM as **Off**.
2. Right-click the VM → **Settings… → Security**. **Untick Enable Secure Boot**. Leave the TPM on. Click OK.
3. Start the VM again and log in.

### 0.7 Use an Enhanced Session (sound and file copy)
**Hyper-V VMs have no virtual sound card.** The VM gets a **"Remote Audio"** device only when you connect with an *enhanced session*. The same session also lets you copy and paste files from your PC into the VM.
1. In the VM window menu, go to **View → Enhanced Session**. If it's greyed out, enable it on the host: Hyper-V Manager → **Hyper-V Settings… → Enhanced Session Mode Policy** and **Enhanced Session Mode**, both ticked.
2. In the connect dialog, open **Show Options → Local Resources → Remote audio → Settings…** and choose **Play on this computer**. Under **Remote audio recording**, choose **Don't record**.
3. Click **Connect** and log in.
4. Check: inside the VM, `mmsys.cpl` → Playback shows **Remote Audio**, and a YouTube video plays sound on your PC's speakers.

### 0.8 Turn on test signing (in the VM)
1. Press **Win**, type `cmd`, right-click **Command Prompt** → **Run as administrator** → Yes.
2. Run:
   ```
   bcdedit /set testsigning on
   ```
   It must print **"The operation completed successfully."**
   - If it says *"The value is protected by Secure Boot policy"*, Secure Boot is still on. Redo step 0.6.
3. Reboot:
   ```
   shutdown /r /t 0
   ```
4. After the reboot, the bottom-right corner of the desktop shows **"Test Mode, Windows 11 Pro, Build …"**. That's expected and means it worked.
5. Optional check, in the admin prompt: `bcdedit /enum {current}` should list `testsigning Yes`.

### 0.9 Install the test tools (in the VM)
1. **Audacity:** in the VM's browser, open **audacityteam.org → Download → Windows**. Run the 64-bit installer with the defaults.
2. **DebugView** (recommended): download it from **learn.microsoft.com/sysinternals/downloads/debugview**. Unzip it to `C:\Tools\DebugView\`. No install is needed.
3. Create the folder `C:\vcable`. The bundle goes there in Part 1.

### 0.10 Take the clean checkpoint (host)
1. Shut the VM down cleanly (Start → Power → Shut down), so the checkpoint is a clean state.
2. In Hyper-V Manager, right-click the VM → **Checkpoint**.
3. In the **Checkpoints** pane, right-click the new checkpoint → **Rename** → `clean-testmode`.
4. To go back to it later: right-click `clean-testmode` → **Apply…** → **Apply**. Everything you did after the checkpoint is discarded.

**Report:** Hyper-V/VMware/VirtualBox, Windows build (run `winver` in the VM), and that "Test Mode" shows.

### Other hypervisors
- **VMware Workstation:**
  - Make a Windows 11 x64 VM. VMware adds an encrypted TPM for you.
  - After installing Windows, power it off and go to **VM Settings → Options → Advanced → untick "Enable secure boot"**.
  - VMware has a real virtual sound card, so you don't need an enhanced session.
  - Use a VMware **snapshot** instead of a checkpoint.
- **VirtualBox 7:**
  - Create a Windows 11 VM with EFI and TPM 2.0.
  - After installing, power it off and go to **Settings → System → untick Enable Secure Boot**.
  - Set **Audio → Host Audio Driver: Default, Output enabled**.
  - Use a **snapshot**.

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
1. In `mmsys.cpl` → **Recording** → cable recording device → **Properties → Listen**: tick **Listen to this device**, choose the VM's speakers (**Remote Audio** in a Hyper-V enhanced session), then OK.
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

**Automated:** on the host run `.\tools\latency-in-vm.ps1` (5 runs per mode, min / median / max, report in `out\vm\last-latency-report.txt`). It uses the tester's frame-exact method: every frame of the test signal is unique, so the exact frame 0 is timestamped when it leaves the playback stream and when it arrives in a capture packet. The Audacity click test above is an optional cross-check. Shared-mode runs from the remote PowerShell session record only silence while nobody is signed in to the VM (exclusive mode works). The likely cause is that Windows mutes shared-mode audio from a session that is not the active console session; run shared mode while signed in to the VM window.

---

## Part 6: Stress and stability

**Automated:** on the host (Administrator PowerShell) run `.\tools\stress-in-vm.ps1`. It runs rows 6.1, 6.2, 6.4-6.7 plus a blue-screen check and prints a PASS/FAIL table (saved to `outm\last-stress-report.txt`). Add `-Verifier` for Part 7 (two extra reboots, checkpoint `pre-stress-verifier` first). Row 6.3 is scripted too (`echoline_test.exe --switch-default 5 --exclusive`: flips the default playback device between the cable and another device while playing, then a loopback check), but it needs a second playback device. In this VM that is "Remote Audio", which exists only while you are connected in a VMConnect enhanced session; without it the row reports SKIP. You can also run that command from a command prompt in the VM window.

Do these in order. Keep Audacity or a media player streaming into CABLE Input while the recorder or "Listen" reads CABLE Output, unless a step says otherwise.

| # | Test | Pass |
|---|---|---|
| 6.1 | Start and stop playback **10×** quickly (play/pause in the media player). | No crash. Audio resumes each time, with no burst of old audio on resume. |
| 6.2 | Start and stop **recording** 10× while playback continues. | No crash. Each new recording starts clean. |
| 6.3 | Change the default playback device away from the cable and back, 5×, while playing. | No crash. |
| 6.4 | Device Manager → Virtual Audio Cable → **Disable**, then **Enable**, while streaming. | No crash. Endpoints come back and audio works again. |
| 6.5 | **Sleep** the VM (Start → Power → Sleep), wake it, then play again. Hyper-V guests often have no Sleep: then use Hyper-V Manager → right-click VM → **Save**, then **Start** (save/restore), or Hibernate if offered. | No crash. Audio works after wake/restore. |
| 6.6 | Run `.\uninstall.ps1` **while audio is playing**. | No crash. Device and endpoints disappear, at once or after one reboot (Windows keeps a device that is still in use until reboot). Reboot before 6.7 if it asked for one. |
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
