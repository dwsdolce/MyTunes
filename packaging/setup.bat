@echo off
setlocal enabledelayedexpansion
REM Set MyTunes up so the other scripts here run with no further configuration.
REM
REM   packaging\setup.bat            check, and install what it can
REM   packaging\setup.bat --check    report only, change nothing
REM
REM The cmd counterpart of packaging/setup.

cd /d "%~dp0\.."

set "CHECK_ONLY=0"
if "%~1"=="--check" set "CHECK_ONLY=1"
if not "%~1"=="" if not "%~1"=="--check" (
    echo usage: setup.bat [--check]
    exit /b 1
)
set /a MISSING=0

echo.
echo MyTunes - build environment
echo.
echo Prerequisites (install these yourself)

where cargo >nul 2>&1
if errorlevel 1 (
    if exist "%USERPROFILE%\.cargo\bin\cargo.exe" (
        set "PATH=%USERPROFILE%\.cargo\bin;!PATH!"
        echo   --       cargo is not on this window's PATH yet - open a new one before going on
    )
)
where cargo >nul 2>&1
if errorlevel 1 (
    call :bad "Rust toolchain - https://rustup.rs"
) else (
    for /f "tokens=2" %%v in ('cargo --version 2^>nul') do set "CARGO_VERSION=%%v"
    for /f "tokens=1,2 delims=." %%a in ("!CARGO_VERSION!") do (
        set "CARGO_MAJOR=%%a"
        set "CARGO_MINOR=%%b"
    )
    if !CARGO_MAJOR! GTR 1 (
        call :ok "cargo !CARGO_VERSION!"
    ) else if !CARGO_MINOR! GEQ 92 (
        call :ok "cargo !CARGO_VERSION!"
    ) else (
        call :bad "cargo !CARGO_VERSION! is too old, 1.92 or later is needed - run: rustup update"
    )
)

if exist "%ProgramFiles(x86)%\Microsoft\EdgeWebView\Application" (
    call :ok "WebView2 runtime"
) else if exist "%ProgramFiles%\Microsoft\EdgeWebView\Application" (
    call :ok "WebView2 runtime"
) else (
    echo   --       WebView2 runtime not found - needed by run_win; the installer fetches it
)

echo.
echo Packaging (only needed for build_win)
if exist "%ProgramFiles(x86)%\Inno Setup 6\ISCC.exe" (
    call :ok "Inno Setup 6"
) else (
    echo   --       Inno Setup 6 - needed for the installer:  https://jrsoftware.org/isdl.php
)

echo.
echo Dependencies (this script installs these)
if exist vendor\mpv\libmpv-2.dll (
    call :ok "libmpv"
) else if "%CHECK_ONLY%"=="1" (
    call :bad "libmpv - re-run without --check to download it"
) else (
    echo   ....     downloading libmpv ...
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts\get-mpv.ps1
    if exist vendor\mpv\libmpv-2.dll (
        call :ok "libmpv"
    ) else (
        call :bad "libmpv - the download failed"
    )
)

if "%CHECK_ONLY%"=="0" (
    where cargo >nul 2>&1
    if not errorlevel 1 (
        cargo fetch --locked --quiet
        if errorlevel 1 (
            call :bad "crates - cargo fetch failed"
        ) else (
            call :ok "crates"
        )
    )
)

echo.
if %MISSING% GTR 0 (
    echo %MISSING% thing^(s^) still needed - see the MISSING lines above.
    echo Then run this script again.
    exit /b 1
)
echo Ready.
echo     packaging\run_win.bat      run it from the source
echo     packaging\test_win.bat     run the tests
echo     packaging\build_win.bat    make the installer
exit /b 0

:ok
echo   ok       %~1
exit /b 0

:bad
echo   MISSING  %~1
set /a MISSING+=1
exit /b 0
