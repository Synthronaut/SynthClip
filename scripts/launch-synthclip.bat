@echo off
title SynthClip — Background Capture Daemon
color 0B
cls
echo.
echo   ============================================================
echo     SynthClip  ^|  Zero-Copy NVENC Capture (Phase 2 MVP)
echo   ============================================================
echo.
echo     Alt + Numpad 1   Save Replay   (to D:\SynthClip\clips)
echo     Alt + Numpad 0   Kill Switch   (stop ^& free 100%% GPU)
echo.
echo     Close this window or press Ctrl+C anytime to stop.
echo   ============================================================
echo.

set "EXE=%~dp0..\target\release\synthclip-daemon.exe"
if not exist "%EXE%" (
    echo   [ERROR] Could not find %EXE%
    echo   Ask your AI assistant to run: cargo build --release
    echo.
    pause
    exit /b 1
)

"%EXE%" %*
set "RC=%ERRORLEVEL%"

echo.
if "%RC%"=="0" (
    echo   SynthClip stopped cleanly. Closing in 3 seconds...
    timeout /t 3 >nul
) else (
    echo   [ERROR] SynthClip exited with code %RC%.
    pause
)
