<p align="center">
  <img src="docs/brand/social-preview.png" alt="Echoline: virtual audio cables for Windows 11" width="860">
</p>

<p align="center">
  <a href="https://github.com/1elevenop/Echoline/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/1elevenop/Echoline?color=8b5cf6"></a>
  <a href="https://github.com/1elevenop/Echoline/actions/workflows/build.yml"><img alt="Build" src="https://github.com/1elevenop/Echoline/actions/workflows/build.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="License: GPL-3.0" src="https://img.shields.io/github/license/1elevenop/Echoline?color=8b5cf6"></a>
  <img alt="Windows 11 x64" src="https://img.shields.io/badge/Windows%2011-x64-0078D4">
</p>

<p align="center">
  <b>Free, open-source virtual audio cables for Windows 11.</b><br>
  Play into <b>Input (<i>name</i>)</b>, record from <b>Output (<i>name</i>)</b>: same sound, bit for bit, about 3 ms later.
</p>

<p align="center">
  <a href="https://github.com/1elevenop/Echoline/releases/latest"><b>Download</b></a> ·
  <a href="docs/INSTALL.md"><b>Install guide</b></a> ·
  <a href="#before-you-install-read-the-limitations"><b>Limitations</b></a> ·
  <a href="#build-from-source"><b>Build</b></a>
</p>

<p align="center">
  <img src="docs/screenshots/live-meters.gif" alt="The Echoline app with a cable streaming Spotify: the level meters move with the music" width="860">
  <br><sub>Real recording: Spotify plays into a cable, another app records from it.</sub>
</p>

## Why Echoline

| | |
|---|---|
| 🎚️ **As many cables as you want** | Each cable is its own pair of devices, with its own name. |
| ⚡ **About 3 ms latency** | Low-latency mode for apps that use small audio periods. |
| 🎯 **Bit-exact** | What goes in comes out unchanged, with silence when nothing plays. |
| 🎛️ **Any format per cable** | 44.1 to 192 kHz; 16-bit, 24-bit or 32-bit float; mono to 7.1. |
| 📊 **Live meters and glitch counters** | See which app plays into each cable and which app records from it. |
| 🌗 **Light and Midnight themes** | Follows Windows, or pick one. Lives in the tray. |
| ⌨️ **Command line too** | `echoline add`, `set`, `rename`, `status` for scripts. |
| 🔓 **No admin after install** | Install once as administrator; then any signed-in user can add, change and remove cables and install updates. |
| 🆓 **Free forever** | GPL-3.0. Nobody can sell a closed copy. |

## How it works

```mermaid
flowchart LR
    A["🎵 App that plays<br/>Spotify, game, browser"] -->|plays into| I["Input (Game)"]
    I --> C(["Echoline cable<br/>one clock, ring buffer"])
    C --> O["Output (Game)"]
    O -->|records from| B["🎙️ App that records<br/>OBS, Discord, Audacity"]
```

Both ends of a cable run on one shared clock, so they never drift apart and nothing is dropped
or repeated. The driver never converts the audio: both ends always use the cable's own format.

## Screenshots

| Light | Midnight |
|---|---|
| <img src="docs/screenshots/cables-light.png" alt="Cables page, Light theme"> | <img src="docs/screenshots/streaming-midnight.png" alt="Cables page, Midnight theme, a cable streaming"> |
| **Add a cable** | **Settings** |
| <img src="docs/screenshots/add-cable-light.png" alt="Add a cable dialog" width="380"> | <img src="docs/screenshots/settings.png" alt="Settings page"> |

## Before you install: read the limitations

Echoline's driver is **not signed by Microsoft yet**. Windows only loads unsigned kernel
drivers in **test mode**, and test mode needs **Secure Boot turned off**. That has costs:

| Limitation | What it means for you |
|---|---|
| **Secure Boot must be off** | You turn it off in your PC's UEFI/BIOS setup. The installer explains how and can restart into it. |
| **Test mode must be on** | A "Test Mode" watermark shows on the desktop, and Windows accepts drivers Microsoft has not signed, which is less protection. The installer asks before turning it on. |
| **Anti-cheat games stop working** | Riot Vanguard (Valorant, League of Legends) needs Secure Boot, so those games will not start. Easy Anti-Cheat, BattlEye, FACEIT and similar may refuse test mode too. The installer warns you if it finds them. |
| **Some other apps may refuse to run** | A few banking, DRM or company security apps block PCs in test mode. |
| **Windows 11 on Intel/AMD only** | Not supported: Windows 10, ARM PCs (Snapdragon; most cannot turn Secure Boot off anyway). |
| **Work or school PCs** | IT policies often lock Secure Boot and test mode, so the install cannot finish. |
| **BitLocker** | Changing boot settings can make BitLocker ask for the recovery key. The installer pauses BitLocker for that one restart, but keep your recovery key at hand. |

Works with Memory Integrity (core isolation) on.

**To undo everything:** uninstall Echoline (it offers to turn test mode off), then turn Secure Boot
back on in the UEFI/BIOS setup. Your games and apps work again after that.

These limitations go away once the driver is signed by Microsoft. The plan is free attestation
signing through [OSSign](https://ossign.org/), which needs the project to be public and active for
at least six months.

## Install

1. Download the latest release and unzip it.
2. Double-click **Install.cmd** and allow the Administrator prompt.
3. Follow the prompts. If test mode has to be turned on, Windows restarts once and the install
   finishes by itself after you sign in.

It installs to `C:\Program Files\Echoline`, adds one cable named "Echoline" and starts the
**Echoline Service**. Running Install.cmd again repairs or updates the install and keeps your cables.

The installer is the only step that needs an administrator. After it, the app and the `echoline`
command work from a normal account: the Echoline Service (it runs in the background as part of
Windows) makes the changes for them. It accepts requests only from people signed in to this PC
and the programs they run, never from the network, and it cannot install drivers.

## Use

**Start menu > Echoline** shows your cables with live level meters. Add, change, restart or
remove them there. Then pick **Input (*name*)** as the speaker in the app that plays, and
**Output (*name*)** as the microphone in the app that records.

The same from the command line, in any Command Prompt or PowerShell window (no Administrator
prompt needed):

```powershell
echoline list                                  # all cables
echoline add Game --rate 96000 --bits 24       # new cable: Input (Game) / Output (Game)
echoline set Game --ch 6                       # change it to 5.1
echoline status Game                           # live levels and glitch counters
echoline remove Game
```

More in the [install guide](docs/INSTALL.md#6-everyday-use).

## Uninstall

Settings > Apps > Installed apps > Echoline > Uninstall (or `Uninstall.cmd`). It removes the
Echoline Service, every cable, the driver, the files and the test certificate, then asks whether to
turn test mode off.

## Build from source

Windows 11 x64 with Visual Studio 2022 Build Tools (MSVC v143, Spectre libraries, Windows Driver
Kit) and the .NET 8 SDK:

```powershell
.\build.ps1 -Configuration Release     # driver
.\tools\build-manager.ps1              # app, CLI and their tests
.\tools\make-release.ps1 -NoBuild      # installer folder and zip in out\
```

Driver changes are tested only in a virtual machine (`tools\new-test-vm.ps1` and the
`tools\*-in-vm.ps1` scripts), never on the build PC. Developer notes are in [CLAUDE.md](CLAUDE.md).

## License

GPL-3.0 ([LICENSE](LICENSE)). Anyone who shares or sells Echoline, changed or not, must share the
full source code under the same license. The driver started from Microsoft's MIT-licensed
SimpleAudioSample; see [NOTICE.md](NOTICE.md).

### ASIO

Echoline's mixer supports ASIO devices and includes three virtual ASIO drivers. The ASIO interface
definitions were derived from the Steinberg ASIO SDK 2.3.5 under the GNU General Public License
version 3; see [NOTICE.md](NOTICE.md) and the SDK licence text in
[engine/crates/asio-abi/LICENSE.asiosdk](engine/crates/asio-abi/LICENSE.asiosdk). The virtual ASIO
drivers are licensed under GPL-3.0 with no linking exception.

ASIO® is a registered trademark of Steinberg Media Technologies GmbH. The ASIO name and the ASIO
Compatible Logo are not covered by the GNU General Public License.
