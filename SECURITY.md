# Security

## Reporting a problem

Please report security problems privately through GitHub:
**Security > Report a vulnerability** on this repository. Do not open a public issue.
Include the Echoline version, your Windows build and the steps to reproduce.

## What is in scope

| Part | Notes |
|---|---|
| Driver (`echoline.sys`) | Kernel code. Crashes, memory corruption or anything a normal user can trigger through the audio devices or the Echoline KS property set. |
| `echoline` CLI and Echoline app | Run as Administrator. Input handling (cable names, formats) and the files they write. |
| Installer (`Install.cmd`, `Install.ps1`, `Uninstall.ps1`) | Runs as Administrator, changes boot settings and trusts a certificate. |

## Known, by design

- Releases are **test-signed**. Installing them turns on Windows test mode and needs Secure Boot off,
  which lowers the protection of the whole PC. The README lists the trade-offs. This changes once
  the driver is signed by Microsoft.
- The installer adds its own test certificate to the machine's Trusted Root and Trusted Publisher
  stores. The uninstaller removes it.
