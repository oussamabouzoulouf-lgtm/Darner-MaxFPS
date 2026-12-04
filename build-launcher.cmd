@echo off
setlocal EnableExtensions
cd /d "%~dp0"

rem Default: profile `fast` (~3 min vs 10+ for fat-LTO release on a 48-thread PC).
rem Same code generation as release without one-unit LTO; measured FPS was not
rem meaningfully lower. Pass RELEASE=1 for the fat-LTO build when benchmarking.
set "PROFILE=fast"
set "OUTDIR=target\fast"
if /i "%~1"=="release" goto use_release
if /i "%RELEASE%"=="1" goto use_release
goto build

:use_release
set "PROFILE=release"
set "OUTDIR=target\release"

:build
if /i "%PROFILE%"=="fast" (
  echo [*] Building darner --profile fast (quick; use "build-launcher.cmd release" for fat LTO^)...
  cargo build --locked --profile fast -p darner
) else (
  echo [*] Building darner --release (fat LTO, slow^)...
  cargo build --release --locked -p darner
)
if errorlevel 1 exit /b %errorlevel%

if not exist "%OUTDIR%\darner.exe" (
  echo [!!] %OUTDIR%\darner.exe missing after build.
  exit /b 1
)

rem Cargo also emits victory.exe ([[bin]] in apps/darner); copy is a fallback if a
rem tree is mid-update or only darner.exe was built.
if not exist "%OUTDIR%\victory.exe" (
  echo [*] Copying darner.exe -^> victory.exe for launcher compatibility...
  copy /Y "%OUTDIR%\darner.exe" "%OUTDIR%\victory.exe" >nul
)
if not exist "%OUTDIR%\victory.exe" (
  echo [!!] %OUTDIR%\victory.exe still missing after build.
  exit /b 1
)

echo [OK] Built:
echo     %OUTDIR%\darner.exe
echo     %OUTDIR%\victory.exe
exit /b 0
