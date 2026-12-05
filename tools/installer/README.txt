Echoline - virtual audio cables for Windows 11 (x64)
=====================================================

Each cable has two devices: play into "Input (<name>)", record from "Output (<name>)".
Whatever is played into Input comes out of Output, unchanged, with near-zero delay.

Install
  Double-click Install.cmd and allow the Administrator prompt. That's it:
  - If Windows "test mode" is off, it explains it and asks before turning it on. Then it
    restarts (when you say so) and finishes the install by itself after you sign in.
  - If Secure Boot is on, it tells you how to turn it off and can restart into the
    firmware setup for you. Run Install.cmd again afterwards.
  It installs to C:\Program Files\Echoline and adds a cable named "Echoline".
  Running Install.cmd again repairs or updates the install and keeps your cables.

Why test mode?
  This driver is not signed by Microsoft yet (that needs a paid certificate), so Windows
  only loads it in test mode. Test mode shows a "Test Mode" watermark, lets Windows load
  drivers Microsoft has not signed (less protection), and can make some anti-cheat games
  or banking apps refuse to run.

Use
  - Start menu > Echoline: the cables, live level meters, add / settings / restart / remove.
  - Any command prompt: "echoline list", "echoline add Game", "echoline status Echoline",
    "echoline help". Commands that change cables need an Administrator prompt.

Uninstall
  Settings > Apps > Installed apps > Echoline > Uninstall, or double-click Uninstall.cmd.
  It removes every cable, the driver, the files and the test certificate, then asks
  whether to turn test mode off again.

License
  Echoline is free software under the GNU GPL v3 (LICENSE.txt). Anyone who shares or sells it,
  changed or not, must also share the full source code under the same license. See NOTICE.txt.
