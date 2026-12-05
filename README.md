# Echoline

Free, open-source virtual audio cables for Windows 11.

Each cable adds two audio devices: whatever you play into **Input (*name*)** comes out of
**Output (*name*)**, unchanged and with almost no delay (about 3 ms in low-latency mode).
Make as many cables as you like, each with its own format (44.1 to 192 kHz, 16/24-bit or
32-bit float, mono to 7.1), and watch their levels in the Echoline app.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/cables-midnight.png">
  <img alt="The Echoline app showing one cable with its Input and Output devices and level meters" src="docs/screenshots/cables-light.png">
</picture>

Step-by-step guide: [docs/INSTALL.md](docs/INSTALL.md).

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

It installs to `C:\Program Files\Echoline` and adds one cable named "Echoline". Running
Install.cmd again repairs or updates the install and keeps your cables.

## Use

- **Start menu > Echoline**: your cables with live level meters; add, change, restart or remove them.
- **Command line** (`echoline help`): `echoline list`, `echoline add Game --rate 96000 --bits 24`,
  `echoline status Game`, `echoline remove Game`. Changing cables needs an Administrator prompt.

## Uninstall

Settings > Apps > Installed apps > Echoline > Uninstall (or `Uninstall.cmd`). It removes every
cable, the driver, the files and the test certificate, then asks whether to turn test mode off.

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
