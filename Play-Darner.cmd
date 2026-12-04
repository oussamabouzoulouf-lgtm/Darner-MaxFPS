@echo off
setlocal EnableExtensions DisableDelayedExpansion
if /i "%~1"=="pareto-residency" shift
if /i "%~1"=="-Language" (
  if "%~2"=="" goto usage
  set "DARNER_MENU_LANGUAGE=%~2"
  shift
  shift
)
if not "%~1"=="" goto usage
if not defined DARNER_GAME_DIR set "DARNER_GAME_DIR=%~dp0..\NVIDIA.Xbox.v1.0.2.1"
if not exist "%DARNER_GAME_DIR%\game_scarlett_master.exe" (
  call :show_error "launcher.batch.game_missing" "Set DARNER_GAME_DIR to your own dump folder containing game_scarlett_master.exe."
  exit /b 2
)
set "runner=%~dp0darner-3d-rtx-pareto-residency.exe"
rem Prefer the fast profile (what build-launcher.cmd builds by default).
if not exist "%runner%" set "runner=%~dp0target\fast\victory.exe"
if not exist "%runner%" set "runner=%~dp0target\fast\darner.exe"
if not exist "%runner%" set "runner=%~dp0target\release\victory.exe"
if not exist "%runner%" set "runner=%~dp0target\release\darner.exe"
if not exist "%runner%" (
  call :show_error "launcher.batch.runner_missing" "Extract the Windows release or run build-launcher.cmd (profile fast)."
  exit /b 2
)
rem First exe / empty pipeline cache: `run --execute` opens the preload window itself.
if not defined DARNER_AMBIENT_AIR set "DARNER_AMBIENT_AIR=1.5"
if not defined DARNER_HOME set "DARNER_HOME=%LOCALAPPDATA%\darner"
if not defined DARNER_CACHE_DIR set "DARNER_CACHE_DIR=%DARNER_HOME%\cache-pareto"
rem Game progress (XGameSave) must stay outside the shader cache and stable across launches.
if not defined DARNER_DATA_DIR set "DARNER_DATA_DIR=%DARNER_HOME%\data"
if not exist "%DARNER_HOME%\logs" mkdir "%DARNER_HOME%\logs" 2>nul
if not exist "%DARNER_DATA_DIR%\saves" mkdir "%DARNER_DATA_DIR%\saves" 2>nul
if not defined DARNER_MENU_FILE set "DARNER_MENU_FILE=%DARNER_HOME%\darner-settings.txt"
if not defined DARNER_TEXTURE_NO_WAIT set "DARNER_TEXTURE_NO_WAIT=1"
rem Force relay stage 2 even if a custom launcher exported RELAY=1 (player log: stuck at 1).
set "DARNER_RELAY=2"
if not defined DARNER_WIDE_BACK set "DARNER_WIDE_BACK=1"
if not defined DARNER_WINDOW_MAX set "DARNER_WINDOW_MAX=2560x1440"
if not defined DARNER_PACK_SMALL set "DARNER_PACK_SMALL=1"
rem Drop a stale Streamline path that has no DLL (logs pointed at C:\dev\sdk\streamline-...).
if defined DARNER_STREAMLINE_DIR if not exist "%DARNER_STREAMLINE_DIR%\sl.interposer.dll" (
  echo [!] Clearing bad DARNER_STREAMLINE_DIR=%DARNER_STREAMLINE_DIR%
  set "DARNER_STREAMLINE_DIR="
)
if not defined DARNER_CARD_REHASH_RUNS set "DARNER_CARD_REHASH_RUNS=1"
if not defined DARNER_JOIN_COPIES set "DARNER_JOIN_COPIES=1"
if not defined DARNER_INDIRECT_WINDOW set "DARNER_INDIRECT_WINDOW=1"
if not defined DARNER_RELAY_COPY set "DARNER_RELAY_COPY=1"
if not defined DARNER_CARD_STEPS set "DARNER_CARD_STEPS=2"
if not defined DARNER_INDIRECT_BATCH set "DARNER_INDIRECT_BATCH=2"
if not defined DARNER_MAP_THREADS set "DARNER_MAP_THREADS=1"
if not defined DARNER_CARD_AWAKE set "DARNER_CARD_AWAKE=0"
if not defined DARNER_SHOW_AFTER set "DARNER_SHOW_AFTER=1"
if not defined DARNER_AMBIENT set "DARNER_AMBIENT=0.8"
if not defined DARNER_THIN set "DARNER_THIN=1"
if not defined DARNER_JOIN_PARTS set "DARNER_JOIN_PARTS=8"
if not defined DARNER_UPLOAD_AHEAD set "DARNER_UPLOAD_AHEAD=1"
if not defined DARNER_LEVELS_ON_DEMAND set "DARNER_LEVELS_ON_DEMAND=1"
if not defined DARNER_CARD_BUFFERS_MIN_KB set "DARNER_CARD_BUFFERS_MIN_KB=64"
if not defined DARNER_PIPELINE_BOOK set "DARNER_PIPELINE_BOOK=1"
rem Mouse look (360): MNK + capture + warp so the cursor does not stop at the window edge.
if not defined DARNER_MNK set "DARNER_MNK=1"
if not defined DARNER_MOUSE_CAPTURE set "DARNER_MOUSE_CAPTURE=1"
if not defined DARNER_MOUSE_WARP set "DARNER_MOUSE_WARP=1"
if not defined DARNER_LOG if not defined RUST_LOG set "DARNER_LOG=info"
rem In-game subtitles / speech / menus (not the Darner F1 UI). Override in F1 > Display.
if not defined DARNER_GAME_LOCALE set "DARNER_GAME_LOCALE=fr-FR"
rem Prefer Series X + DLSS Quality from seeded settings (30 fps target). series-s here is only
rem a fallback when darner-settings.txt has no console row yet.
if not exist "%LOCALAPPDATA%\darner\nvidia-sdk\Streamline\bin\x64\sl.interposer.dll" if not exist "%~dp0nvidia-sdk\Streamline\bin\x64\sl.interposer.dll" (
  echo [!] DLSS/Streamline not found beside the runner or in %%LOCALAPPDATA%%\darner\nvidia-sdk
  echo [!] Without it, expect ~15 fps. Run Get-NVIDIA-DLSS.cmd once, then relaunch.
)
"%runner%" run "%DARNER_GAME_DIR%\game_scarlett_master.exe" --console series-x --execute
exit /b %errorlevel%

:usage
call :show_error "launcher.batch.usage" "Usage: Play-Darner.cmd [pareto-residency] [-Language LANG]"
exit /b 2

:show_error
if not exist "%~dp0scripts\locale.ps1" goto fallback_error
if not exist "%~dp0locales\en.json" goto fallback_error
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\locale.ps1" -DarnerKey "%~1"
exit /b

:fallback_error
echo %~2 1>&2
exit /b
