@echo off
setlocal EnableExtensions
echo.
echo Looking for Darner play logs...
echo.

set "FOUND="
for %%D in (
  "%LOCALAPPDATA%\darner\logs"
  "%LOCALAPPDATA%\Darner\logs"
  "%USERPROFILE%\AppData\LocalLow\darner\logs"
  "%~dp0logs"
  "%~dp0darner-logs"
  "%~dp0target\release"
) do (
  if exist "%%~D\LAST-LOG.txt" (
    echo [OK] LAST-LOG.txt in %%~D
    type "%%~D\LAST-LOG.txt"
    set "FOUND=1"
  )
  if exist "%%~D\darner-play-*.log" (
    echo [OK] logs in %%~D
    dir /b /o-d "%%~D\darner-play-*.log" 2>nul
    set "FOUND=1"
  )
)

if not defined FOUND (
  echo [!] No log found yet.
  echo     1^) Update Source + Build the runner
  echo     2^) Launch the game once
  echo     3^) Run this script again
  echo.
  echo Also check F1 start console for a line:  Log: ...
  echo Or paste this in Explorer address bar:
  echo   %%LOCALAPPDATA%%\darner\logs
  echo.
  explorer "%LOCALAPPDATA%\darner"
) else (
  if exist "%LOCALAPPDATA%\darner\logs" explorer "%LOCALAPPDATA%\darner\logs"
  if exist "%LOCALAPPDATA%\Darner\logs" explorer "%LOCALAPPDATA%\Darner\logs"
)

echo.
pause
exit /b 0
