@echo off
REM Run MyTunes from the current source, building first if needed.
REM
REM A debug build, for working on the code; packaging\build_win.bat makes the
REM optimised one. It shares its settings and library with an installed MyTunes.
REM Set MYTUNES_DATA_DIR to an empty folder to keep them apart.

setlocal
cd /d "%~dp0\.."
where cargo >nul 2>&1
if errorlevel 1 (
    echo cargo is not on PATH. Run packaging\setup.bat first.
    exit /b 1
)
cargo run -p mytunes -- %*
exit /b %errorlevel%
