@echo off
REM Run all the tests against the current source.
REM
REM   packaging\test_win.bat [cargo test args...]
REM
REM Anything you pass is handed to cargo: "packaging\test_win.bat composer" runs
REM only the tests with "composer" in their name.

setlocal
cd /d "%~dp0\.."
where cargo >nul 2>&1
if errorlevel 1 (
    echo cargo is not on PATH. Run packaging\setup.bat first.
    exit /b 1
)
cargo test --workspace %*
exit /b %errorlevel%
