# Notices

MyTunes is under the GNU General Public License, version 3 or later. Its
installers also contain libraries by others, as separate files that you can
replace with your own builds.

## Windows

`libmpv-2.dll` is [mpv](https://mpv.io) with [FFmpeg](https://ffmpeg.org) and
other libraries, under the GNU Lesser General Public License, version 3 or
later. It is the LGPL build from
[zhongfly/mpv-winbuild](https://github.com/zhongfly/mpv-winbuild), unchanged;
`scripts/get-mpv.ps1` names the exact release. That project has the build
scripts and links to the source.

## macOS

`libmpv.2.dylib` and the other libraries in `Contents/Frameworks` are mpv, FFmpeg
and what they need, under the GNU General Public License, version 2 or later
(some parts under other, compatible licences). They come from
[IINA](https://github.com/iina/iina), changed only so that they find each other
(`scripts/get-mpv-mac` does that, and names the exact release). IINA's repository
says how they are built and links to the source.

The texts of these licences are in the `licenses` folder of the installed program
(on a Mac: `Contents/Resources/licenses`).
