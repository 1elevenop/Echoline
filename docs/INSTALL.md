# Install and use Echoline, step by step

This guide is for Windows 11 on an Intel or AMD PC. Read the
[limitations in the README](../README.md#before-you-install-read-the-limitations) first: Echoline
needs **Secure Boot off** and **Windows test mode on** until the driver is signed by Microsoft.

## 1. Before you start

| Check | How |
|---|---|
| Windows 11, 64-bit Intel/AMD | Settings > System > About: "System type" says x64-based. |
| You are an administrator | The installer asks for an Administrator prompt. |
| BitLocker recovery key at hand | Settings > Privacy & security > Device encryption, or your Microsoft account. |
| No games that need Secure Boot | Valorant and League of Legends (Riot Vanguard) will not start while Echoline is installed. |

## 2. Download

1. Open the [Releases page](../../releases) and download `Echoline-<version>.zip`.
2. Right-click the zip > **Properties** > tick **Unblock** if it shows > **OK**.
3. Right-click the zip > **Extract All**.

## 3. Turn off Secure Boot (only if it is on)

The installer checks this for you. If Secure Boot is on, it explains the steps and can restart your
PC straight into the UEFI/BIOS setup.

1. In the setup screen, find **Secure Boot** (often under *Boot* or *Security*) and set it to **Disabled**.
2. Save and exit (often F10).

The menu names differ by PC maker. Search "<your PC model> disable Secure Boot" if you cannot find it.

## 4. Run the installer

1. Double-click **Install.cmd** and press **Yes** on the Administrator prompt.
2. Read the summary and answer **Y** to go on.
3. If test mode is off, the installer turns it on and asks to restart. After the restart, sign in:
   the install finishes by itself in a window that opens after sign-in.
4. When it says **Done**, press Enter.

You now have one cable named **Echoline**, the app in the Start menu, and the `echoline` command.
A "Test Mode" watermark shows in the bottom-right corner of the desktop. That is expected.

## 5. Check that it works

1. Open **Settings > System > Sound**. You see **Input (Echoline)** under Output devices and
   **Output (Echoline)** under Input devices.
2. Open **Echoline** from the Start menu. Your cable shows with its meter.
3. Play music into **Input (Echoline)** (choose it as the output device in the music app).
   The meter moves.
4. In any recording app (OBS, Audacity, Discord), pick **Output (Echoline)** as the microphone.
   You hear or record the music.

![The Echoline app with one cable: Input (Echoline) on the left, Output (Echoline) on the right, level meters below](screenshots/cables-light.png)

## 6. Everyday use

| To do this | In the app | Or in an Administrator prompt |
|---|---|---|
| Add a cable | **Add cable** | `echoline add Game` |
| Change its format | Cable > **Settings** | `echoline set Game --rate 96000 --bits 24` |
| Rename it | Cable > **Settings** | `echoline rename Game Stream` |
| Restart it | Cable > **Restart** | `echoline restart Game` |
| Remove it | Cable > **Remove** | `echoline remove Game` |
| See levels and glitch counters | The cable card | `echoline status Game` |

`echoline help` lists every command. Changing cables needs administrator rights; reading levels does not.

![The Add a cable dialog: name, sample rate, bit depth, channels and safety gap](screenshots/add-cable-light.png)

**Settings** has the theme (System, Light or Midnight), Reduce motion, and whether closing the window
keeps Echoline in the tray. Each cable's own format and latency are in that cable's settings.

![The Settings page with Theme, Reduce motion and Keep running in the tray](screenshots/settings.png)

**Updates** (from version 1.1): once a day Echoline asks GitHub whether a newer release is out and says so
in the tray. Nothing is installed until you click the notice (or **Install** in Settings) and agree. It then
downloads the release zip, checks its SHA-256 checksum and that every file that runs as administrator is
signed with the same certificate as your copy of Echoline, runs the installer, and opens Echoline again.
If a check fails, nothing is installed and the release page opens so you can install by hand. Turn
**Check for updates** off in Settings to stop the daily check; the tray's **Check for updates** still works.

## 7. Uninstall

1. **Settings > Apps > Installed apps > Echoline > Uninstall**, or run `Uninstall.cmd`.
2. It removes every cable, the driver, the files and the test certificate.
3. Answer **Y** when it asks to turn test mode off, then restart.
4. Turn **Secure Boot** back on in the UEFI/BIOS setup.

## Problems

| Symptom | Fix |
|---|---|
| The installer stops at "Secure Boot is on" | Do step 3, then run Install.cmd again. |
| No Echoline devices in Sound settings | Run Install.cmd again (it repairs). Then check Device Manager > Sound for a yellow mark. |
| BitLocker asks for the recovery key | Enter it once. The installer pauses BitLocker for one restart, but some PCs ask anyway. |
| A game says the system is not secure | Uninstall Echoline and turn Secure Boot back on (step 7). |
| Recording is silent | Make sure the player uses **Input (*name*)** and the recorder **Output (*name*)** of the **same** cable. |

Report bugs in [Issues](../../issues). Report security problems privately, see [SECURITY.md](../SECURITY.md).
