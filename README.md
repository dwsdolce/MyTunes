# MyTunes

A music player for your own [Jellyfin](https://jellyfin.org) server, with a
column browser like the one in iTunes. It is for Windows and macOS.

It shows the tags in your files as they are, and never changes your music.

## Build it

Run `setup` once. It says what is missing, and downloads what it can.

|                    | Windows, cmd or PowerShell | Windows, Cygwin or Git Bash | macOS                 |
| ------------------ | -------------------------- | --------------------------- | --------------------- |
| Set up             | `packaging\setup.bat`      | `packaging/setup`           | `packaging/setup`     |
| Run from source    | `packaging\run_win.bat`    | `packaging/run_win`         | `packaging/run_mac`   |
| Test               | `packaging\test_win.bat`   | `packaging/test_win`        | `packaging/test_mac`  |
| Make the installer | `packaging\build_win.bat`  | `packaging/build_win`       | `packaging/build_mac` |

Installers go in the `installer` folder. You need [Rust](https://rustup.rs) and,
for the Windows installer, [Inno Setup 6](https://jrsoftware.org/isdl.php).

The version is the one in `Cargo.toml` followed by the number of commits, such as
`0.1.0.37`. The title bar and View > About MyTunes show it as `0.1.0 (37)`.

`build_mac` signs and notarises if `~/.config/macsign.env` sets
`CODESIGN_IDENTITY` and `NOTARY_PROFILE`. Without them the image works on the Mac
that made it; other Macs ask for confirmation at the first start.

Uninstalling keeps your settings and the local copy of the library, in
`%LOCALAPPDATA%\app.mytunes.player` on Windows and
`~/Library/Application Support/app.mytunes.player` on a Mac.

## Licence

Copyright (C) 2026 David Smith

MyTunes is free software: you can redistribute it and/or modify it under the
terms of the GNU General Public License as published by the Free Software
Foundation, either version 3 of the License, or (at your option) any later
version. It comes without any warranty. See [LICENSE](LICENSE).

The installers also contain libraries by others; see [NOTICES.md](NOTICES.md).
