@echo off
setlocal
REM Build the Windows installer.
REM
REM   packaging\build_win.bat          build and package
REM   packaging\build_win.bat app      build only, no installer
REM   packaging\build_win.bat help
REM
REM Produces:
REM   installer\MyTunes_V<version>.exe
REM
REM Run packaging\setup.bat once first.

cd /d "%~dp0\.."

set "MODE=%~1"
if not defined MODE set "MODE=installer"
if /i not "%MODE%"=="app" if /i not "%MODE%"=="installer" (
    echo build_win.bat [app^|installer]
    echo   app        build the program only: target\release\mytunes.exe
    echo   installer  the above, and the installer ^(default^)
    if /i "%MODE%"=="help" exit /b 0
    exit /b 1
)

where cargo >nul 2>&1
if errorlevel 1 goto missing
if not exist vendor\mpv\libmpv-2.dll goto missing
set "ISCC=%ProgramFiles(x86)%\Inno Setup 6\ISCC.exe"
if /i "%MODE%"=="installer" if not exist "%ISCC%" (
    echo Inno Setup 6 is missing. Install it from https://jrsoftware.org/isdl.php
    exit /b 1
)

set "VERSION="
for /f %%v in ('powershell -NoProfile -ExecutionPolicy Bypass -File packaging\version.ps1') do set "VERSION=%%v"
if not defined VERSION exit /b 1
echo Building MyTunes %VERSION%
cargo build --release --locked -p mytunes
if errorlevel 1 (
    echo The build failed. If it could not write mytunes.exe, close MyTunes first.
    exit /b 1
)
if /i "%MODE%"=="app" (
    echo Built target\release\mytunes.exe
    exit /b 0
)

if not exist installer mkdir installer
del /q installer\MyTunes_V*.exe 2>nul
echo Compressing (about a minute)
"%ISCC%" packaging\mytunes.iss >build\inno.log
if errorlevel 1 (
    type build\inno.log
    echo Creating the installer failed
    exit /b 1
)
echo Created installer\MyTunes_V%VERSION%.exe
exit /b 0

:missing
echo Something is missing. Run packaging\setup.bat first.
exit /b 1
